//! 插件进程的主循环：连宿主、收帧、维护打开的会话、执行宿主投来的动作。

use std::collections::HashMap;
use std::sync::Arc;

use flick_domain::{
    ActionId, ActionInput, ActionRequest, Deadline, InvocationId, PluginContext, PluginPaths,
    SurfaceSessionId,
};
use flick_plugin::ActionSpec;
use flick_plugin_protocol::SurfaceHost;
use flick_plugin_ipc::{Connection, HostMessage, PluginMessage, WireError};
use flick_plugin_ui::NativeSurfaceRegistry;

use crate::IpcSurfaceHost;

/// 一个已打开的会话窗口。
///
/// `host` 是插件视图用它回话的句柄：底栏写入与窗口命令都经它变成帧。
/// 窗口本身由插件进程自己的 gpui 事件循环创建（见 [`crate::ui_loop`]），
/// 这里只记会话与句柄。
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
/// 只做「收帧 → 分派」：网络读写在本运行时里，视图与窗口在 gpui 线程上
/// （[`crate::ui_loop::UiLoop`]）。两者之间只有 channel，所以测试不需要
/// 显示设备也能跑这一段。
pub struct PluginRunner {
    /// 连接本身。`None` 表示这个 `PluginRunner` 不持有连接，只能经
    /// [`PluginRunner::send`] 往外投递——分帧收发交给别人做（见
    /// [`PluginRunner::from_outgoing`]）。
    connection: Option<Connection>,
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
    /// 宿主可调用的动作表。
    ///
    /// 宿主只知道动作 id（清单里报上去的那些），执行的是插件自己的处理器——
    /// 所以动作的实现留在插件进程里，不走宿主。
    actions: HashMap<String, ActionSpec>,
    /// 开窗指令送进 gpui 线程的入口。
    ///
    /// `None` 表示这个进程只跑协议循环、不开窗口（测试与 `--no-ui` 场景）。
    windows: Option<tokio::sync::mpsc::UnboundedSender<crate::ui_loop::WindowRequest>>,
}

impl PluginRunner {
    /// 用一条已建立的连接构造。
    pub fn with_connection(
        connection: Connection,
        plugin_id: String,
        surfaces: NativeSurfaceRegistry,
    ) -> Self {
        Self {
            connection: Some(connection),
            plugin_id,
            surfaces,
            sessions: Vec::new(),
            actions: HashMap::new(),
            outbound: tokio::sync::mpsc::unbounded_channel(),
            windows: None,
        }
    }

    /// 登记宿主可以调用的动作。
    ///
    /// 与 [`PluginRunner::start`] 分开：动作表要等插件 crate 的 `actions()`
    /// 准备好才能交进来，而 `start` 只负责握手。
    pub fn with_actions(mut self, actions: Vec<ActionSpec>) -> Self {
        self.set_actions(actions);
        self
    }

    /// 已登记的动作 id，按字典序。
    pub fn action_ids(&self) -> Vec<String> {
        self.actions.keys().cloned().collect()
    }

    /// 接上 gpui 线程：此后宿主发来的 `OpenWindow` 会真的开出一扇窗。
    pub fn with_windows(
        mut self,
        windows: tokio::sync::mpsc::UnboundedSender<crate::ui_loop::WindowRequest>,
    ) -> Self {
        self.windows = Some(windows);
        self
    }

    /// 不持连接、只凭一条出口构造。
    ///
    /// 进程里通常只有一条线程该碰连接：调用方已经把它交给
    /// [`crate::window::spawn_transport`] 做分帧收发，这里只留写侧出口。
    ///
    /// 这条路径**也需要**自我介绍：宿主等的就是首帧 `Hello`，不发就没人认得
    /// 这个进程。所以 [`PluginRunner::hello`] 拿来即可，由调用方在收帧循环
    /// 起头处投出去（此时连接已建好，早于任何 `OpenWindow`）。
    pub fn from_outgoing(
        outgoing: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
        plugin_id: String,
        surfaces: NativeSurfaceRegistry,
    ) -> Self {
        let (_, receiver) = tokio::sync::mpsc::unbounded_channel();
        Self {
            connection: None,
            plugin_id,
            surfaces,
            sessions: Vec::new(),
            actions: HashMap::new(),
            outbound: (outgoing, receiver),
            windows: None,
        }
    }

    /// 直接往外投一帧。
    ///
    /// 不持连接时这是唯一的出路；持连接时与 `outbound` 等价，但**不会**立刻
    /// 落到线上（要等 [`PluginRunner::flush_outbound`]）。
    pub fn send(&mut self, message: PluginMessage) -> Result<(), WireError> {
        self.outbound
            .0
            .send(message)
            .map_err(|_| WireError::Closed)
    }

    /// 接上一张动作表：此后宿主的 `RunAction` 会在这里执行。
    pub fn set_actions(&mut self, actions: Vec<ActionSpec>) {
        for spec in actions {
            self.actions
                .insert(spec.descriptor.id.as_str().to_string(), spec);
        }
    }

    /// 向宿主回话的出口（`IpcSurfaceHost` 与 UI 线程共用同一条通道）。
    pub fn outgoing(&self) -> tokio::sync::mpsc::UnboundedSender<PluginMessage> {
        self.outbound.0.clone()
    }

    /// 自我介绍帧：说自己是谁、有哪些 Surface。
    ///
    /// 宿主把首帧 `Hello` 当作握手（`PluginSupervisor` 会卡在这里等，超时就判
    /// 启动失败），所以**每条接上宿主的路径都得发它**。两条建 runner 的路
    /// （[`PluginRunner::start`] 与 [`PluginRunner::from_outgoing`]）共用这一份
    /// 构造，免得只改一处、另一条路默默连上却不说话。
    pub fn hello(&self) -> PluginMessage {
        let surfaces = self
            .surfaces
            .metas()
            .into_iter()
            .map(|(plugin_id, surface_id, meta)| {
                debug_assert_eq!(plugin_id, self.plugin_id, "注册表里混进了别的插件");
                (surface_id, meta)
            })
            .collect();
        PluginMessage::Hello {
            plugin_id: self.plugin_id.clone(),
            surfaces,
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
        let hello = runner.hello();
        runner.write(&hello).await?;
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
                ref surface,
                ..
            } => {
                tracing::debug!(%session_id, %surface, "宿主请求打开窗口");
                let host: Arc<dyn SurfaceHost> =
                    Arc::new(IpcSurfaceHost::new(session_id, self.outbound.0.clone()));
                self.sessions.push(PluginSession {
                    session_id,
                    needs_search,
                    surface: surface.clone(),
                    host,
                });
                // 会话先记上：窗口建不出来时插件仍要能回一句「关了吧」，
                // 而不是让宿主对着一扇永远不开的窗等下去。
                if let Some(windows) = &self.windows
                    && let Some(request) = crate::ui_loop::OpenRequest::from_message(&message)
                    && windows
                        .send(crate::ui_loop::WindowRequest::Open(request))
                        .is_err()
                {
                    tracing::warn!(%session_id, "gpui 线程已退出，开不了窗");
                }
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
                if let Some(windows) = &self.windows {
                    let _ =
                        windows.send(crate::ui_loop::WindowRequest::Close(session_id));
                }
            }
            HostMessage::Call { seq, call } => {
                let result = self.run_call(call).await;
                let frame = PluginMessage::CallResult { seq, result };
                self.write(&frame).await?;
            }
            HostMessage::Outcome { .. }
            | HostMessage::Query { .. }
            | HostMessage::SetTheme { .. } => {}
            HostMessage::Shutdown(()) => return Ok(false),
        }
        self.flush_outbound().await?;
        Ok(true)
    }

    /// 执行宿主投来的一次调用。
    ///
    /// 宿主只会投「跑这个插件的动作」——动作的实现留在插件进程里，宿主只送
    /// id。别的 [`HostCall`](flick_plugin_protocol::HostCall) 是插件**请宿主**
    /// 代劳的方向，不该绕回来，回一句「不认识」比假装成功好。
    async fn run_call(&mut self, call: flick_plugin_protocol::HostCall) -> Result<(), String> {
        let flick_plugin_protocol::HostCall::RunAction { action } = call else {
            return Err(format!("插件进程不代劳宿主调用：{call:?}"));
        };
        let Some(spec) = self.actions.get(&action).map(|spec| spec.handler.clone()) else {
            return Err(format!("插件没有动作：{action}"));
        };
        let action_id = ActionId::new(action.clone()).map_err(|error| error.to_string())?;
        let request = ActionRequest {
            invocation_id: InvocationId::new(),
            action_id,
            input: ActionInput::none(),
            source: flick_domain::ActionSource::Ui,
            deadline: Deadline::from_secs(30),
        };
        let outcome = spec
            .invoke(request, self.action_context())
            .await
            .map_err(|error| error.to_string())?;
        tracing::debug!(action, ?outcome, "插件进程执行完动作");
        Ok(())
    }

    /// 给动作处理器一份最小上下文。
    ///
    /// 插件进程拿不到宿主的设置与数据存储；需要它们的动作要在返回值里说明，
    /// 而不是在这里假装拥有。
    fn action_context(&self) -> PluginContext {
        PluginContext::new(
            Arc::new(flick_domain::Uncancelable),
            flick_domain::ConfigSnapshot::empty(),
            self.plugin_id.clone(),
            Arc::new(NoopPaths),
        )
    }

    /// 测试用：从连接上读一条宿主消息。
    ///
    /// 生产路径里收帧归 `spawn_transport`，`PluginRunner` 只在测试中亲自读。
    #[cfg(test)]
    async fn read_host_for_test(&mut self) -> Result<HostMessage, WireError> {
        let Some(connection) = self.connection.as_mut() else {
            return Err(WireError::Closed);
        };
        connection.read_host().await
    }

    /// 主循环：收帧直到宿主断开或发来 `Shutdown`。
    ///
    /// 队列里还压着插件发往宿主的消息时不能只等读——否则底栏写入会一直
    /// 攒到下一次收到宿主消息才发出去。`select!` 让两个方向同时推进。
    pub async fn run(&mut self) -> Result<(), WireError> {
        // 连接在整个循环里被借用：`select!` 的两个分支都要用到它，不能
        // 中途再借一次 `self`。所以这里把它取出来，结束时放回去。
        let Some(mut connection) = self.connection.take() else {
            return Err(WireError::Rejected(
                "这个 runner 不持连接：收帧交给 spawn_transport 了".into(),
            ));
        };
        let outcome = self.run_with(&mut connection).await;
        self.connection = Some(connection);
        outcome
    }

    /// [`PluginRunner::run`] 的本体；连接借在外面。
    async fn run_with(&mut self, connection: &mut Connection) -> Result<(), WireError> {
        loop {
            tokio::select! {
                incoming = connection.read_host() => match incoming {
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
                        match connection.write_plugin(&message).await {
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

    /// 回一帧给宿主。
    ///
    /// 有连接就直接写；不持连接（由 `spawn_transport` 代劳收发）就走队列，
    /// 由调用方的 select 循环把队列接到线上。
    async fn write(&mut self, message: &PluginMessage) -> Result<(), WireError> {
        match self.connection.as_mut() {
            Some(connection) => connection.write_plugin(message).await,
            None => self
                .outbound
                .0
                .send(message.clone())
                .map_err(|_| WireError::Closed),
        }
    }

    async fn flush_outbound(&mut self) -> Result<(), WireError> {
        let Some(connection) = self.connection.as_mut() else {
            // 不持连接时没人需要从队列里取，队列另有出口。
            return Ok(());
        };
        while let Ok(message) = self.outbound.1.try_recv() {
            match connection.write_plugin(&message).await {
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

    /// 一个永远成功的动作处理器，用来验证「宿主送 id，插件自己跑」。
    struct OpensSurface;

    #[async_trait::async_trait]
    impl flick_plugin::ActionHandler for OpensSurface {
        async fn invoke(
            &self,
            _request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
            Ok(flick_domain::ActionOutcome::open_surface("page"))
        }
    }

    fn action_spec(id: &'static str) -> ActionSpec {
        ActionSpec {
            descriptor: flick_domain::ActionDescriptor::new(
                ActionId::from_static(id),
                "demo",
                Vec::new(),
                flick_domain::ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(OpensSurface),
        }
    }

    /// 宿主投来的 `RunAction` 由插件自己执行，并原样回一个成功的应答。
    #[tokio::test]
    async fn host_call_runs_the_plugins_own_action() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let mut plugin = runner(plugin_stream).with_actions(vec![action_spec("demo.open")]);
        // 宿主写、插件读、插件处理：`handle` 直接回一帧。
        host.write_host(&HostMessage::Call {
            seq: 9,
            call: flick_plugin_protocol::HostCall::RunAction {
                action: "demo.open".into(),
            },
        })
        .await
        .expect("宿主写");
        let message = plugin.read_host_for_test().await.expect("插件读");
        plugin.handle(message).await.expect("处理");
        match host.read_plugin().await.expect("插件应答") {
            PluginMessage::CallResult { seq, result } => {
                assert_eq!(seq, 9);
                assert!(result.is_ok(), "动作应当执行成功：{result:?}");
            }
            other => panic!("应当是 CallResult，实际 {other:?}"),
        }
    }

    /// 动作 id 拼错时必须报错，而不是假装跑过了——宿主会据此把用户带到
    /// 一个不存在的页面。
    #[tokio::test]
    async fn unknown_action_is_reported_as_an_error() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let mut plugin = runner(plugin_stream).with_actions(vec![action_spec("demo.open")]);
        host.write_host(&HostMessage::Call {
            seq: 3,
            call: flick_plugin_protocol::HostCall::RunAction {
                action: "demo.missing".into(),
            },
        })
        .await
        .expect("宿主写");
        let message = plugin.read_host_for_test().await.expect("插件读");
        plugin.handle(message).await.expect("处理");
        match host.read_plugin().await.expect("插件应答") {
            PluginMessage::CallResult { result, .. } => {
                let error = result.expect_err("不该成功");
                assert!(error.contains("demo.missing"), "错误里要点出 id：{error}");
            }
            other => panic!("应当是 CallResult，实际 {other:?}"),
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

    /// 接了 gpui 线程之后，开窗消息要变成一条开窗指令送到那边。
    #[tokio::test]
    async fn open_window_reaches_the_ui_thread() {
        let (_host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut plugin = runner(plugin_stream).with_windows(tx);
        let session = SurfaceSessionId::new();
        plugin.handle(open_window(session)).await.expect("打开窗口");

        match rx.try_recv().expect("应收到开窗指令") {
            crate::ui_loop::WindowRequest::Open(open) => {
                assert_eq!(open.session_id, session);
                assert_eq!(open.surface, "page");
                assert!(!open.footer);
            }
            crate::ui_loop::WindowRequest::Close(_) => panic!("期待开窗，却收到关窗"),
        }
    }

    /// 关窗消息同样要传到 UI 线程，否则插件进程里的窗口会一直开着。
    #[tokio::test]
    async fn close_window_reaches_the_ui_thread() {
        let (_host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut plugin = runner(plugin_stream).with_windows(tx);
        let session = SurfaceSessionId::new();
        plugin.handle(open_window(session)).await.expect("打开窗口");
        let _ = rx.try_recv().expect("先收掉开窗");
        plugin
            .handle(HostMessage::CloseWindow { session_id: session })
            .await
            .expect("关闭窗口");

        match rx.try_recv().expect("应收到关窗指令") {
            crate::ui_loop::WindowRequest::Close(closed) => assert_eq!(closed, session),
            crate::ui_loop::WindowRequest::Open(_) => panic!("期待关窗，却收到开窗"),
        }
    }

    /// 没接 UI 线程时（纯协议进程）开窗只登记会话，不 panic。
    #[tokio::test]
    async fn open_window_without_ui_thread_only_registers_the_session() {
        let (_host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut plugin = runner(plugin_stream);
        plugin
            .handle(open_window(SurfaceSessionId::new()))
            .await
            .expect("打开窗口");
        assert_eq!(plugin.sessions().len(), 1);
    }
}

/// 没有路径可给的插件路径实现：插件进程里的动作不该写盘。
struct NoopPaths;

impl PluginPaths for NoopPaths {
    fn data_dir(&self, _plugin_id: &str) -> Option<std::path::PathBuf> {
        None
    }

    fn cache_dir(&self, _plugin_id: &str) -> Option<std::path::PathBuf> {
        None
    }

    fn tmp_dir(&self, _plugin_id: &str) -> Option<std::path::PathBuf> {
        None
    }
}
