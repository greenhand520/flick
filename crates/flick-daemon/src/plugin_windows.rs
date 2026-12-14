//! 宿主侧：把 Surface 窗口的请求投给插件进程。
//!
//! 窗口由插件进程自己开、自己画（`SurfaceOpen::rendered_by_plugin`）时，宿主
//! 这边只剩三件事：
//!
//! 1. **开**：动作返回的 Surface 到了，把主题、样式、尺寸一并装进 `OpenWindow`
//!    发过去；
//! 2. **改**：插件想调尺寸时会从连接上发回来，宿主转成
//!    `HostToUi::SurfaceResized` 让外壳改窗；
//! 3. **关**：Surface 会话结束（面板收起、表面被替换），发 `CloseWindow`，
//!    否则插件那边的窗口会一直挂在屏幕上。
//!
//! 尺寸在这里就算好，不走「外壳来问」的往返：外壳手里没有插件的视图，问它
//! 没有答案，而守护进程本来就拿得到 `SurfaceOpen` 里的 `needs_search` 与
//! `geometry`，算得出来。

use std::collections::HashMap;
use std::sync::Arc;

use flick_domain::theme::ThemeSnapshot;
use flick_domain::{HostToUi, NativeSurfaceMeta, WindowControlStyle};
use flick_domain::{SurfaceOpen, SurfaceSessionId};
use flick_plugin_ipc::{HostMessage, PluginMessage, PluginRequest, PluginSupervisor};
use flick_plugin_protocol::SurfaceStyle;
use tokio::sync::{Mutex, mpsc};

/// 单条连接的收帧循环：读到一条插件消息就投给所有订阅方。
///
/// 连接是独占的（读写都要锁），所以整个进程只能有这一条读循环——多开一条
/// 两条帧会互相截断。
async fn read_frames(
    plugin_id: String,
    supervisor: Arc<PluginSupervisor>,
    mut listeners: Vec<mpsc::UnboundedSender<PluginMessage>>,
) {
    loop {
        let message = supervisor.recv().await;
        match message {
            Ok(message) => {
                listeners.retain(|sink| sink.send(message.clone()).is_ok());
                if listeners.is_empty() {
                    break;
                }
            }
            Err(error) => {
                tracing::debug!(%plugin_id, %error, "插件连接结束，收帧循环退出");
                break;
            }
        }
    }
}

/// 谁在画这扇窗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOwner {
    /// 插件进程自己开窗口。
    PluginProcess,
    /// 宿主外壳开窗口。
    Host,
}

impl WindowOwner {
    /// 按 [`SurfaceOpen::rendered_by_plugin`] 判断。
    pub fn of(open: &SurfaceOpen) -> Self {
        if open.rendered_by_plugin {
            Self::PluginProcess
        } else {
            Self::Host
        }
    }
}

/// 开窗时随 `OpenWindow` 一起过去的宿主侧上下文。
///
/// 主题与样式每帧都可能变（用户切主题），所以不存进 [`PluginWindows`]，由调用
/// 方每次开窗时现取。
#[derive(Debug, Clone)]
pub struct HostChrome {
    /// 当前主题快照。
    pub theme: ThemeSnapshot,
    /// 窗口控制按钮风格。
    pub window_controls: WindowControlStyle,
}

impl Default for HostChrome {
    fn default() -> Self {
        Self {
            theme: ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark),
            window_controls: WindowControlStyle::default(),
        }
    }
}

/// 进程外插件的窗口总管。
///
/// 只持有**还活着**的那些插件进程；插件崩了会在下次投递时由 supervisor 报
/// 断连，不用心跳。
pub struct PluginWindows {
    supervisors: Mutex<HashMap<String, Arc<PluginSupervisor>>>,
    /// 每个会话归哪个插件，用来把「关窗」找回到正确的进程。
    owners: Mutex<HashMap<SurfaceSessionId, String>>,
    /// 想接插件回帧的一方排队登记；登记后由 [`Self::add`] 为每个进程开一条
    /// 收帧任务。
    listeners: Mutex<Vec<mpsc::UnboundedSender<PluginMessage>>>,
    /// 各插件在 `Hello` 里自报的 Surface 元数据。
    ///
    /// 进程外插件的 Surface 清单只活在那个进程的注册表里，宿主手里没有代码可
    /// 问；不把它记下来，`--surface <plugin>/<surface>` 就解析不到任何条目。
    declared: Mutex<HashMap<String, Vec<(String, NativeSurfaceMeta)>>>,
}

impl Default for PluginWindows {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginWindows {
    /// 建一张空的进程表。往外壳投事件由调用方自己持出口
    /// （守护进程里是 [`DaemonIpcDispatcher::on_plugin_message`]）。
    pub fn new() -> Self {
        Self {
            supervisors: Mutex::new(HashMap::new()),
            owners: Mutex::new(HashMap::new()),
            listeners: Mutex::new(Vec::new()),
            declared: Mutex::new(HashMap::new()),
        }
    }

    /// 订阅所有插件进程发回来的消息。
    ///
    /// 只登记出口，不开任务：进程是后来才拉起的，开的时候一并接上已有的订阅。
    pub async fn subscribe(&self, sink: mpsc::UnboundedSender<PluginMessage>) {
        self.listeners.lock().await.push(sink);
    }

    /// 登记一个已经握手的插件进程。
    ///
    /// `Hello` 在握手时已经被 supervisor 读掉（它要用首帧校验 id），所以
    /// Surface 元数据随 `supervisor` 一起进来，这里顺手记下——否则
    /// `<plugin_id>/<surface_id>` 在宿主侧无从解析。
    pub async fn add(&self, supervisor: PluginSupervisor) {
        let plugin_id = supervisor.plugin_id().to_string();
        self.declare_surfaces(&plugin_id, supervisor.surfaces().to_vec())
            .await;
        let supervisor = Arc::new(supervisor);
        self.supervisors
            .lock()
            .await
            .insert(plugin_id.clone(), Arc::clone(&supervisor));
        let listeners: Vec<mpsc::UnboundedSender<PluginMessage>> =
            self.listeners.lock().await.clone();
        if !listeners.is_empty() {
            tokio::spawn(read_frames(plugin_id, supervisor, listeners));
        }
    }

    /// 拿到某个插件的进程。
    pub async fn supervisor(&self, plugin_id: &str) -> Option<Arc<PluginSupervisor>> {
        self.supervisors.lock().await.get(plugin_id).cloned()
    }

    /// 记下某个插件在 `Hello` 里自报的 Surface 元数据。
    ///
    /// 宿主侧没有进程外插件的视图代码，Surface 清单只能由插件自己交代。重复
    /// 登记（插件重连）以最后一次为准：同一个 id 对应同一份代码，不会有第二种
    /// 答案，留旧值只会让目录显示过时的标题。
    pub async fn declare_surfaces(
        &self,
        plugin_id: &str,
        surfaces: impl IntoIterator<Item = (String, NativeSurfaceMeta)>,
    ) {
        let mut declared = self.declared.lock().await;
        // 插件可能把元数据里的 plugin_id 写错：这里一律以它自报的 id 为准，
        // 免得一份清单把条目挂到别的插件名下。
        declared.insert(
            plugin_id.to_string(),
            surfaces.into_iter().collect::<Vec<_>>(),
        );
    }

    /// 所有插件自报的 Surface 元数据，按 `(plugin_id, surface_id, meta)` 排出。
    ///
    /// 运行时只吃这一种形状（`set_native_surface_metadata`），所以在这里拼好。
    pub async fn declared_surfaces(&self) -> Vec<(String, String, NativeSurfaceMeta)> {
        self.declared
            .lock()
            .await
            .iter()
            .flat_map(|(plugin_id, surfaces)| {
                surfaces
                    .iter()
                    .map(move |(surface_id, meta)| (plugin_id.clone(), surface_id.clone(), meta.clone()))
            })
            .collect()
    }

    /// 收掉所有插件进程。
    ///
    /// 退出时先关插件的窗口再关宿主的：反过来插件会看到「宿主没了」而走异常
    /// 路径，日志里全是无意义的断连。
    pub async fn shutdown_all(self: &Arc<Self>) {
        let drained: Vec<Arc<PluginSupervisor>> = self
            .supervisors
            .lock()
            .await
            .drain()
            .map(|(_, s)| s)
            .collect();
        for supervisor in drained {
            // `PluginSupervisor::shutdown` 吃所有权，`Arc` 只剩这一份引用时才能拆出来。
            match Arc::try_unwrap(supervisor) {
                Ok(owned) => {
                    owned.shutdown().await;
                }
                Err(shared) => {
                    tracing::warn!(plugin_id = %shared.plugin_id(), "插件进程仍被引用，跳过优雅退出");
                }
            }
        }
    }

    /// 请插件进程开一扇窗。
    ///
    /// 插件没在跑时直接报错并告诉用户，而不是假装开过了：窗口归插件画，
    /// 宿主没有任何办法替它画一扇出来。
    pub async fn open(
        &self,
        open: &SurfaceOpen,
        chrome: &HostChrome,
        surface_style: SurfaceStyle,
    ) -> Result<(), String> {
        let Some(plugin_id) = open.plugin_id.clone() else {
            return Err("Surface 没有归属插件".into());
        };
        let supervisor = self
            .supervisor(&plugin_id)
            .await
            .ok_or_else(|| format!("插件 {plugin_id} 没有在运行"))?;
        let session_id = open.session_id;
        self.owners
            .lock()
            .await
            .insert(session_id, plugin_id.clone());
        let message = HostMessage::OpenWindow {
            session_id,
            needs_search: open.needs_search,
            surface: open.surface_id.clone(),
            params: open.params.clone(),
            theme: chrome.theme.clone(),
            style: surface_style,
            window_controls: chrome.window_controls,
            footer: open.footer,
        };
        match supervisor.open_window(message).await {
            Ok(flick_plugin_ipc::PluginWindowReply::Opened) => Ok(()),
            Ok(flick_plugin_ipc::PluginWindowReply::Disconnected) => {
                Err(format!("插件 {plugin_id} 的进程已经不在了"))
            }
            // 插件自己报告开不出来（例如 Surface id 对不上）：原因原样转给用户。
            Ok(flick_plugin_ipc::PluginWindowReply::Failed(reason)) => {
                Err(format!("插件 {plugin_id} 没打开窗口：{reason}"))
            }
            Err(error) => Err(format!("插件 {plugin_id} 写不进去：{error}")),
        }
    }

    /// 让插件关掉某个会话的窗口。
    ///
    /// 会话已经结束，窗口留着没有意义——用户关掉面板后屏幕上还剩一个插件
    /// 窗口，比什么都难解释。
    /// 这条插件调用该由谁来答。
    ///
    /// 设置这类调用由插件自己发起，消息里已经写了插件 id，直接用；将来若出现
    /// 不带 id 的调用，再按 `owners` 从会话反查。
    pub fn plugin_of_call(&self, call: &flick_plugin_protocol::HostCall) -> Option<String> {
        use flick_plugin_protocol::HostCall;
        match call {
            HostCall::PluginSettingsGet { plugin_id }
            | HostCall::PluginSettingsSecret { plugin_id, .. } => Some(plugin_id.clone()),
            _ => None,
        }
    }

    pub async fn close(&self, session_id: SurfaceSessionId) {
        let Some(plugin_id) = self.owners.lock().await.remove(&session_id) else {
            return;
        };
        if let Some(supervisor) = self.supervisor(&plugin_id).await {
            supervisor.close_window(session_id);
        }
    }

    /// 插件从连接上发回来的一条消息。
    ///
    /// 返回 `Some` 表示这条消息是宿主需要接手的（目前只有尺寸请求）；其余
    /// （底栏、导航、回执）各走各的路，这里返回 `None` 让人别重复处理。
    pub fn translate(&self, message: &flick_plugin_ipc::PluginMessage) -> Option<HostToUi> {
        let flick_plugin_ipc::PluginMessage::Request {
            session_id,
            request,
        } = message
        else {
            return None;
        };
        use flick_plugin_protocol::HostCall;
        match request {
            PluginRequest::Resize { min, max } => {
                // 两个方向都得声明才有确定尺寸；只给一侧时交给外壳自己夹。
                let size = match (min.as_ref(), max.as_ref()) {
                    (Some(min), Some(max)) if min == max => Some(*min),
                    _ => None,
                };
                Some(HostToUi::SurfaceResized {
                    session_id: *session_id,
                    size,
                })
            }
            // 插件在自己的 Surface 之间切换：宿主这边要开新会话、收旧会话，
            // 交给 UI 泵去办（`UiToHost::Surface` 那条路太窄，走不动）。
            PluginRequest::Call {
                call: HostCall::SelfSurface { surface_id, params },
                ..
            } => Some(HostToUi::SelfSurfaceRequested {
                session_id: *session_id,
                surface_id: surface_id.clone(),
                params: params.clone(),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::PluginKind;

    fn open(rendered_by_plugin: bool, session_id: SurfaceSessionId) -> SurfaceOpen {
        SurfaceOpen {
            surface_id: "page".into(),
            session_id,
            needs_search: false,
            plugin_id: Some("demo".into()),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            rendered_by_plugin,
            geometry: None,
            footer: false,
        }
    }

    /// 谁画窗只看 `rendered_by_plugin`：宿主包里没有进程外插件的视图。
    #[test]
    fn owner_follows_the_rendering_flag() {
        let session = SurfaceSessionId::new();
        assert_eq!(
            WindowOwner::of(&open(true, session)),
            WindowOwner::PluginProcess
        );
        assert_eq!(WindowOwner::of(&open(false, session)), WindowOwner::Host);
    }

    /// 尺寸请求原样转给外壳；宿主不替插件改这个数。
    #[test]
    fn resize_is_forwarded() {
        let windows = PluginWindows::new();
        let session = SurfaceSessionId::new();
        let event = windows
            .translate(&flick_plugin_ipc::PluginMessage::Request {
                session_id: session,
                request: PluginRequest::Resize {
                    min: Some((640.0, 480.0)),
                    max: Some((640.0, 480.0)),
                },
            })
            .expect("应当转成宿主事件");
        assert_eq!(
            event,
            HostToUi::SurfaceResized {
                session_id: session,
                size: Some((640.0, 480.0))
            }
        );
    }

    /// 只给了一侧约束时没有确定尺寸，交给外壳按当前值处理。
    #[test]
    fn open_ended_resize_carries_no_size() {
        let windows = PluginWindows::new();
        let session = SurfaceSessionId::new();
        let event = windows
            .translate(&flick_plugin_ipc::PluginMessage::Request {
                session_id: session,
                request: PluginRequest::Resize {
                    min: Some((640.0, 480.0)),
                    max: None,
                },
            })
            .expect("仍要通知外壳");
        assert_eq!(
            event,
            HostToUi::SurfaceResized {
                session_id: session,
                size: None
            }
        );
    }

    /// 其它窗口请求（关、跳转、提示）不在这里处理。
    #[test]
    fn unrelated_requests_are_left_alone() {
        let windows = PluginWindows::new();
        assert!(
            windows
                .translate(&flick_plugin_ipc::PluginMessage::Request {
                    session_id: SurfaceSessionId::new(),
                    request: PluginRequest::CloseWindow,
                })
                .is_none()
        );
        assert!(
            windows
                .translate(&flick_plugin_ipc::PluginMessage::Invalidate(()))
                .is_none()
        );
    }

    /// 没在跑的插件：开窗直接报错，不去凭空造一个 supervisor。
    #[tokio::test]
    async fn opening_a_plugin_that_is_not_running_reports_it() {
        let windows = PluginWindows::new();
        let error = windows
            .open(
                &open(true, SurfaceSessionId::new()),
                &HostChrome::default(),
                SurfaceStyle::default(),
            )
            .await
            .expect_err("应当报错");
        assert!(error.contains("demo"), "错误里要点名插件：{error}");
        assert!(
            PluginKind::SubProcess.renders_in_plugin_process(),
            "这个用例的前提是进程外插件由自己画窗"
        );
    }

    /// 空表时也查得到空，不 panic。
    #[tokio::test]
    async fn a_fresh_table_has_no_processes() {
        let windows = PluginWindows::new();
        assert!(windows.supervisor("demo").await.is_none());
        assert!(windows.declared_surfaces().await.is_empty());
    }

    fn meta(title: &str) -> flick_domain::NativeSurfaceMeta {
        flick_domain::NativeSurfaceMeta {
            title: title.into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            settings_surface: false,
            footer: false,
        }
    }

    /// `Hello` 里的清单要能原样交出去：运行时靠它把 `<plugin>/<surface>`
    /// 解析成可打开的条目，缺了它进程外插件的 Surface 在宿主侧就是查无此项。
    #[tokio::test]
    async fn declared_surfaces_are_handed_out_flat() {
        let windows = PluginWindows::new();
        windows
            .declare_surfaces(
                "demo",
                vec![("page".to_string(), meta("页面")), ("other".into(), meta("另一页"))],
            )
            .await;
        let mut declared = windows.declared_surfaces().await;
        declared.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(declared.len(), 2);
        assert_eq!(declared[0].0, "demo");
        assert_eq!(declared[0].1, "other");
        assert_eq!(declared[1].2.title, "页面");
    }

    /// 插件重连会再报一次清单：以最后一次为准，不留旧标题。
    #[tokio::test]
    async fn a_second_hello_replaces_the_first() {
        let windows = PluginWindows::new();
        windows
            .declare_surfaces("demo", vec![("page".to_string(), meta("旧标题"))])
            .await;
        windows
            .declare_surfaces("demo", vec![("page".to_string(), meta("新标题"))])
            .await;
        let declared = windows.declared_surfaces().await;
        assert_eq!(declared.len(), 1, "同名 Surface 不该留下两条");
        assert_eq!(declared[0].2.title, "新标题");
    }
}
