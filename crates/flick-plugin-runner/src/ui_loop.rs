//! 插件进程的窗口表：在 gpui 线程上替宿主开窗。
//!
//! 分工：后台线程（[`crate::window::spawn_transport`]）负责收帧，读到宿主的
//! `OpenWindow` 就通过 [`WindowRequest`] 把「开这扇窗」丢给本模块；gpui 主线程
//! 是同步的、不能 await，两边只靠 channel 说话。
//!
//! 窗口用宿主那套 [`flick_plugin_ui_gpui::window`]：置顶、圆角、尺寸口径全在
//! 那边，插件进程不长出第二套。视图也是宿主用的同一个
//! [`DetachedSurfaceView`]，差别只在它手里那份出口背后接的是 IPC。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::SurfaceSessionId;
use flick_domain::UiToHost;
use flick_plugin_ipc::{HostMessage, PluginMessage};
use flick_plugin_ui::NativeSurfaceRegistry;
use flick_plugin_ui_gpui::detached::DetachedSurfaceView;
use flick_plugin_ui_gpui::window;
use gpui_kit::*;

use crate::ipc_ui_host::{IpcHost, command_to_message, ui_event_to_message};

/// 后台线程发给 UI 线程的一条窗口指令。
///
/// 走一个普通 `std::sync::mpsc`：收帧在 tokio 线程上，落地在 gpui 线程上，
/// 两边都不是异步等待，用不着 `await`。
pub enum WindowRequest {
    /// 宿主要求打开一扇窗。
    Open(OpenRequest),
    /// 宿主要求关掉一扇窗。
    Close(SurfaceSessionId),
}

/// 一次开窗请求画图需要的全部上下文。
///
/// 字段与 [`HostMessage::OpenWindow`] 一一对应；单独成类型只是免得 gpui 闭包里
/// 反复解构，而且这些字段都得跨线程搬过来。
#[derive(Debug, Clone)]
pub struct OpenRequest {
    /// 宿主分配的会话 id。
    pub session_id: SurfaceSessionId,
    /// 是否带搜索框。
    pub needs_search: bool,
    /// 要渲染的 Surface id。
    pub surface: String,
    /// 打开参数。
    pub params: std::collections::BTreeMap<String, String>,
    /// 宿主主题快照。
    pub theme: flick_domain::ThemeSnapshot,
    /// 两侧共用的视觉方式。
    pub style: flick_plugin_protocol::SurfaceStyle,
    /// 窗口控制按钮风格。
    pub window_controls: flick_domain::WindowControlStyle,
    /// 是否显示底栏。
    pub footer: bool,
}

impl OpenRequest {
    /// 从宿主的开窗消息拆出来；不是开窗消息时 `None`。
    pub fn from_message(message: &HostMessage) -> Option<Self> {
        match message {
            HostMessage::OpenWindow {
                session_id,
                needs_search,
                surface,
                params,
                theme,
                style,
                window_controls,
                footer,
            } => Some(Self {
                session_id: *session_id,
                needs_search: *needs_search,
                surface: surface.clone(),
                params: params.clone(),
                theme: theme.clone(),
                style: style.clone(),
                window_controls: *window_controls,
                footer: *footer,
            }),
            _ => None,
        }
    }
}

/// 插件进程的窗口表。
///
/// 只在 gpui 主线程上使用：`dispatch` 经 [`AsyncApp::update`] 把闭包送回主线程
/// 后才碰这里的 `HashMap`。
pub struct UiLoop {
    plugin_id: String,
    surfaces: Arc<NativeSurfaceRegistry>,
    /// 向宿主回话的通道。
    outgoing: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
    /// 已开的窗：会话 id → 窗口句柄。
    windows: HashMap<SurfaceSessionId, AnyWindowHandle>,
    /// 已开窗数，用于级联错开。
    opened: usize,
}

impl UiLoop {
    /// 构造。
    pub fn new(
        plugin_id: String,
        surfaces: Arc<NativeSurfaceRegistry>,
        outgoing: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
    ) -> Self {
        Self {
            plugin_id,
            surfaces,
            outgoing,
            windows: HashMap::new(),
            opened: 0,
        }
    }

    /// 把一条窗口指令送回 gpui 主线程执行。
    ///
    /// UI 线程已经退出时返回 `false`：调用方据此收尾，别对着开不出来的窗傻等。
    pub fn dispatch(&mut self, request: WindowRequest, cx: &AsyncApp) -> bool {
        cx.update(|cx| {
            self.apply(request, cx);
            true
        })
    }

    /// 在 gpui 主线程上同步执行：收帧线程攒下的请求由 gpui 侧的定时任务
    /// 取空后直接调它。
    ///
    /// 调用方**必须**已经站在 UI 线程上——窗口句柄只在这一侧有意义。
    pub fn apply_here(&mut self, request: WindowRequest, cx: &mut App) {
        self.apply(request, cx);
    }

    /// 还有没有开着的窗。
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    fn apply(&mut self, request: WindowRequest, cx: &mut App) {
        match request {
            WindowRequest::Open(open) => self.open(open, cx),
            WindowRequest::Close(session_id) => self.close(session_id, cx),
        }
    }

    fn open(&mut self, open: OpenRequest, cx: &mut App) {
        // 宿主的主题快照在开窗消息里：插件进程不自己拍脑袋定颜色，先把它落到
        // gpui-kit 的全局主题上，视图里任何组件取色都对得上宿主那一侧。
        flick_plugin_ui_gpui::theme::apply_component_theme(&open.theme, None, cx);
        // 同一会话重复开窗：激活已有的那扇，不叠第二扇。
        if let Some(existing) = self.windows.get(&open.session_id) {
            let _ = existing.update(cx, |_, window, _| window.activate_window());
            return;
        }
        let spec = window::surface_window_spec(
            &*flick_plugin_ui_gpui::detached::screen(),
            self.opened,
            open.needs_search,
            None,
            open.footer,
        );
        let session_id = open.session_id;
        let plugin_id = self.plugin_id.clone();
        let surfaces = Arc::clone(&self.surfaces);
        let outgoing = self.outgoing.clone();
        let host = IpcHost::new();
        let host_for_view = host.clone();
        let (close_tx, mut close_rx) =
            tokio::sync::mpsc::unbounded_channel::<AnyWindowHandle>();
        let (surface_tx, mut surface_rx) =
            tokio::sync::mpsc::unbounded_channel::<UiToHost>();

        // 视图的两条出口都翻成帧：一条是它自己发的 `UiToHost`，一条是我们
        // 交给它的 `IpcHost` 队列。转发放在独立任务里，视图侧仍是同步 `send`，
        // 不阻塞主线程。任务在开窗之前起：窗口先关掉时 `close_rx` 的发送端
        // 随之落地，任务照样能收尾。
        let outgoing_for_view = outgoing.clone();
        cx.background_spawn(async move {
            loop {
                let messages = tokio::select! {
                    Some(event) = surface_rx.recv() => {
                        ui_event_to_message(session_id, &event)
                            .into_iter()
                            .collect::<Vec<_>>()
                    }
                    Some(_handle) = close_rx.recv() => break,
                    else => break,
                };
                for message in messages {
                    if outgoing_for_view.send(message).is_err() {
                        return;
                    }
                }
            }
        })
        .detach();

        // 视图要等窗口建好才能造，而 `open_surface_window` 的闭包是 `Fn`
        // （建窗口失败时它可能被再调一次），所以造好的实体没法直接搬出来——
        // 塞进一个共享格子，闭包每次重造都覆盖它。
        let view_slot: Rc<RefCell<Option<Entity<DetachedSurfaceView>>>> =
            Rc::new(RefCell::new(None));
        let view_slot_for_view = view_slot.clone();
        let spec_for_view = spec.clone();
        let built = window::open_surface_window(cx, spec_for_view, move |window, cx| {
            let mut view = None;
            // 一次开窗只建一个视图：闭包若被重调（建窗失败重试），原视图已经
            // 被替换掉，再造一个只会多出一份没人看的实体。
            let surfaces = surfaces.clone();
            let plugin_id = plugin_id.clone();
            let close_tx = close_tx.clone();
            let surface_tx = surface_tx.clone();
            let host_for_view = host_for_view.clone();
            let entity = cx.new(|cx| {
                let built = DetachedSurfaceView::with_host(
                    session_id,
                    open.needs_search,
                    None,
                    open.window_controls,
                    open.theme.clone(),
                    surfaces,
                    Some(plugin_id),
                    open.surface.clone(),
                    open.params.clone(),
                    None,
                    None,
                    close_tx,
                    surface_tx,
                    None,
                    open.footer,
                    host_for_view,
                    window,
                    cx,
                );
                view = Some(cx.entity().clone());
                built
            });
            *view_slot_for_view.borrow_mut() = view.or(Some(entity));
            view_slot_for_view.borrow().clone().expect("刚写入")
        });
        match built {
            Ok(handle) => {
                let Some(view) = view_slot.borrow().clone() else {
                    tracing::error!(%session_id, "窗口建好了却没有视图");
                    return;
                };
                self.windows.insert(session_id, handle);
                self.opened += 1;
                // 视图每帧把插件排下的宿主调用取走执行，执行结果攒在 `IpcHost`
                // 里；`observe` 正好每帧之后跑一次，就在这里清空它。
                let outgoing = self.outgoing.clone();
                let host = host;
                cx.observe(&view, move |_, _cx| {
                    flush_host(session_id, &host, &outgoing);
                })
                .detach();
            }
            Err(error) => {
                tracing::error!(%error, %session_id, "插件进程开窗失败");
                let _ = self.outgoing.send(PluginMessage::Request {
                    session_id,
                    request: flick_plugin_ipc::PluginRequest::CloseWindow,
                });
            }
        }
    }

    fn close(&mut self, session_id: SurfaceSessionId, cx: &mut App) {
        if let Some(handle) = self.windows.remove(&session_id) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

/// 把一扇窗里 [`IpcHost`] 排下的命令发出去。
///
/// 单独成函数是为了能在不开窗口的测试里验证「命令 → 帧」这一层。
pub fn flush_host(
    session_id: SurfaceSessionId,
    host: &IpcHost,
    outgoing: &tokio::sync::mpsc::UnboundedSender<PluginMessage>,
) {
    for command in host.take() {
        for message in command_to_message(session_id, &command) {
            if outgoing.send(message).is_err() {
                return;
            }
        }
    }
}
