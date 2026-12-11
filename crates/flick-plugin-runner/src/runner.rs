//! 插件进程的主循环：连宿主、收帧、维护打开的会话。

use std::sync::Arc;

use flick_domain::SurfaceSessionId;
use flick_plugin_ipc::{Connection, HostMessage, PluginMessage, WireError};
use flick_plugin_protocol::SurfaceHost;
use flick_plugin_surface::NativeSurfaceRegistry;

use crate::IpcSurfaceHost;

/// 一个已打开的会话窗口。
///
/// `host` 是插件 UI 用它回话的句柄：底栏写入与窗口命令都经它变成帧。
/// 插件进程内没有窗口框架（窗口由宿主创建），所以这里只记会话与句柄，
/// 真正的视图由宿主那侧的 UI 线程渲染。
pub struct PluginSession {
    /// 宿主分配的会话 id。
    pub session_id: SurfaceSessionId,
    /// 该 Surface 是否需要搜索框。
    pub needs_search: bool,
    /// 要渲染的 Surface id。
    pub surface: String,
    /// 回话用的宿主句柄。
    pub host: Arc<dyn SurfaceHost>,
}

impl std::fmt::Debug for PluginSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginSession")
            .field("session_id", &self.session_id)
            .field("needs_search", &self.needs_search)
            .field("surface", &self.surface)
            .finish_non_exhaustive()
    }
}

/// 插件进程运行时。
///
/// 只做「收帧 → 分派」，不做渲染：窗口由宿主创建，插件进程只维持会话表与
/// 回话通道。这样插件进程不必链接 gpui，也就能在没有显示设备的场景里跑。
pub struct PluginRunner {
    connection: Connection,
    plugin_id: String,
    surfaces: NativeSurfaceRegistry,
    sessions: Vec<PluginSession>,
    /// 插件 → 宿主方向的消息出口。
    ///
    /// 由 [`PluginRunner::handle`] 在每条消息后清空并写回线上；`IpcSurfaceHost`
    /// 从同一通道入队，插件 UI 线程因此不需要 await。
    outbound: (
        tokio::sync::mpsc::UnboundedSender<PluginMessage>,
        tokio::sync::mpsc::UnboundedReceiver<PluginMessage>,
    ),
}

impl PluginRunner {
    /// 用一条已建立的连接构造。
    pub fn with_connection(
        connection: Connection,
        plugin_id: String,
        surfaces: NativeSurfaceRegistry,
    ) -> Self {
        Self {
            connection,
            plugin_id,
            surfaces,
            sessions: Vec::new(),
            outbound: tokio::sync::mpsc::unbounded_channel(),
        }
    }

    /// 连上宿主并完成自我介绍。
    ///
    /// `Hello` 必须随身带上自有 Surface 的元数据：宿主拿到它才能把
    /// `<plugin_id>/<surface_id>` 解析成可打开的条目。
    pub async fn start(
        socket: &std::path::Path,
        plugin_id: String,
        surfaces: NativeSurfaceRegistry,
    ) -> Result<Self, WireError> {
        let connection = Connection::connect(socket).await?;
        let mut runner = Self::with_connection(connection, plugin_id, surfaces);
        let metas = runner
            .surfaces
            .metas()
            .into_iter()
            .map(|(plugin_id, surface_id, meta)| {
                debug_assert_eq!(plugin_id, runner.plugin_id, "注册表里混进了别的插件");
                (surface_id, meta)
            })
            .collect();
        let hello = PluginMessage::Hello {
            plugin_id: runner.plugin_id.clone(),
            surfaces: metas,
        };
        runner.connection.write_plugin(&hello).await?;
        Ok(runner)
    }

    /// 本窗口的回话句柄；插件 UI 用它推底栏、发窗口命令。
    pub fn host_for(&self, session_id: SurfaceSessionId) -> Option<Arc<dyn SurfaceHost>> {
        self.sessions
            .iter()
            .find(|session| session.session_id == session_id)
            .map(|session| session.host.clone())
    }

    /// 处理一条宿主消息；`Ok(false)` 表示应当退出进程。
    pub async fn handle(&mut self, message: HostMessage) -> Result<bool, WireError> {
        match message {
            HostMessage::Welcome { host_version } => {
                tracing::debug!(%host_version, plugin_id = %self.plugin_id, "插件已连上宿主");
            }
            HostMessage::OpenWindow {
                session_id,
                needs_search,
                surface,
                ..
            } => {
                tracing::debug!(%session_id, %surface, "宿主请求打开窗口");
                let host: Arc<dyn SurfaceHost> =
                    Arc::new(IpcSurfaceHost::new(session_id, self.outbound.0.clone()));
                self.sessions.push(PluginSession {
                    session_id,
                    needs_search,
                    surface,
                    host,
                });
            }
            HostMessage::CloseWindow { session_id } => {
                let before = self.sessions.len();
                self.sessions
                    .retain(|session| session.session_id != session_id);
                if self.sessions.len() == before {
                    // 宿主关一个插件不认识的会话：会话表两侧不同步了，
                    // 记一笔比静默丢弃更有用。
                    tracing::warn!(%session_id, "关闭了不存在的会话");
                }
            }
            HostMessage::Call { seq, call } => {
                // 宿主调用插件的 action。真正的分派由拿到 `PluginSession`
                // 的 UI 线程做；这一层还没有 action 表，先回一个「已收到」，
                // 免得宿主一直等应答。
                tracing::debug!(seq, ?call, "收到宿主调用，尚无 action 表可执行");
                let result = PluginMessage::CallResult {
                    seq,
                    result: Ok(()),
                };
                self.connection.write_plugin(&result).await?;
            }
            HostMessage::Outcome { .. }
            | HostMessage::Query { .. }
            | HostMessage::SetTheme { .. } => {}
            HostMessage::Shutdown(()) => return Ok(false),
        }
        self.flush_outbound().await?;
        Ok(true)
    }

    /// 主循环：收帧直到宿主断开或发来 `Shutdown`。
    ///
    /// 队列里还压着插件发往宿主的消息时不能只等读——否则底栏写入会一直
    /// 攒到下一次收到宿主消息才发出去。`select!` 让两个方向同时推进。
    pub async fn run(&mut self) -> Result<(), WireError> {
        loop {
            tokio::select! {
                incoming = self.connection.read_host() => match incoming {
                    Ok(message) => {
                        if !self.handle(message).await? {
                            return Ok(());
                        }
                    }
                    Err(WireError::Closed) => {
                        self.flush_outbound_or_ignore().await;
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                },
                queued = self.outbound.1.recv() => {
                    if let Some(message) = queued {
                        match self.connection.write_plugin(&message).await {
                            Ok(()) => {}
                            // 宿主先走了：在这之后再收到的帧也没人读。
                            Err(WireError::Closed) => return Ok(()),
                            Err(error) => return Err(error),
                        }
                    }
                }
            }
        }
    }

    /// 把插件 UI 线程入队的消息全部写回线上。
    async fn flush_outbound(&mut self) -> Result<(), WireError> {
        while let Ok(message) = self.outbound.1.try_recv() {
            match self.connection.write_plugin(&message).await {
                Ok(()) => {}
                Err(WireError::Closed) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// 连接已经断了：丢弃剩余队列，不再尝试写。
    async fn flush_outbound_or_ignore(&mut self) {
        while self.outbound.1.try_recv().is_ok() {}
    }

    /// 已打开的会话。
    pub fn sessions(&self) -> &[PluginSession] {
        &self.sessions
    }

    /// 本插件注册的 Surface 元数据。
    pub fn surfaces(&self) -> &NativeSurfaceRegistry {
        &self.surfaces
    }

    /// 插件 id。
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }
}

#[cfg(test)]
mod tests {
    use flick_domain::{ThemeMode, ThemeSnapshot, WindowControlStyle};
    use flick_plugin_protocol::SurfaceStyle;
    use tokio::net::UnixStream;

    use super::*;

    fn runner(stream: UnixStream) -> PluginRunner {
        PluginRunner::with_connection(
            Connection::from_stream(stream),
            "demo".into(),
            NativeSurfaceRegistry::new(),
        )
    }

    fn open_window(session_id: SurfaceSessionId) -> HostMessage {
        HostMessage::OpenWindow {
            session_id,
            needs_search: false,
            surface: "page".into(),
            params: Default::default(),
            theme: ThemeSnapshot::builtin(ThemeMode::Dark),
            style: SurfaceStyle::default(),
            window_controls: WindowControlStyle::Auto,
            footer: false,
        }
    }

    #[tokio::test]
    async fn shutdown_ends_the_loop() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let mut plugin = runner(plugin_stream);
        host.write_host(&HostMessage::Shutdown(()))
            .await
            .expect("宿主写");
        assert!(plugin.run().await.is_ok());
    }

    #[tokio::test]
    async fn close_window_drops_the_session() {
        let (_host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut plugin = runner(plugin_stream);
        let session = SurfaceSessionId::new();
        plugin.handle(open_window(session)).await.expect("打开窗口");
        assert_eq!(plugin.sessions().len(), 1);
        plugin
            .handle(HostMessage::CloseWindow {
                session_id: session,
            })
            .await
            .expect("关闭窗口");
        assert!(plugin.sessions().is_empty());
        assert!(plugin.host_for(session).is_none());
    }

    /// 会话句柄写出的帧必须真的到线上——这是插件推底栏的唯一路径。
    #[tokio::test]
    async fn session_host_writes_reach_the_wire() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let mut plugin = runner(plugin_stream);
        let session = SurfaceSessionId::new();
        plugin.handle(open_window(session)).await.expect("打开窗口");

        let handle = plugin.host_for(session).expect("应有句柄");
        handle.set_hint(Some(flick_plugin_protocol::FooterSlot::info("回车 打开")));
        // 队列里的帧在下一次 `handle` 之后写回。
        plugin
            .handle(HostMessage::Query {
                session_id: session,
                text: "x".into(),
            })
            .await
            .expect("查询");

        match host.read_plugin().await.expect("宿主读") {
            PluginMessage::Footer {
                session_id,
                slot,
                value,
            } => {
                assert_eq!(session_id, session);
                assert!(matches!(slot, flick_plugin_ipc::FooterSlotKind::Hint));
                assert_eq!(value.expect("应有内容").text, "回车 打开");
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }
}
