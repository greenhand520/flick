//! 面板视图：view 模型 + `Render` 入口。
//!
//! 本文件只保留「视图是什么、能做什么」：状态字段、构造、事件分发与 effect 执行。
//! **渲染按模式拆到同目录的兄弟文件**，`render` 只负责分发：
//!
//! - `search_mode.rs`：全局搜索模式 —— 输入区 + 最近使用 + 搜索结果/结果回显；
//! - `surface_mode.rs`：打开 Surface 模式 —— 输入区 + Surface 内容区（原生视图或不可用提示）；
//! - `native_surface.rs`：Surface 模式的内核实现（会话/几何/主题/搜索同步）。
//!
//! 各模式共用的渲染原料（overlay 根、拖动与关闭手势、输入行与搜索框）留在本文件，
//! 由两个模式文件和 `native_surface.rs` 直接复用。

use crate::clipboard_watch::ClipboardWatch;
use crate::panel::input_capture::{snapshot_from_clipboard_item, snapshot_from_paths};
use crate::panel::state::{AppState, search_disabled};
use crate::panel::widgets::{
    SEARCH_ICON, desired_placeholder, render_attachment_chips, render_svg_image, render_svg_masked,
};
use crate::panel::{
    Attachments, DEBOUNCE_MILLIS, DetachPayload, RUNNING_ROW_DELAY_MILLIS, ViewportLimit,
    desired_size_within, surface_display,
};
use crate::panel::{Effect, UiEvent};
use crate::view::{DetachSurface, HidePanel, SelectNext, SelectPrev, ToggleThemeAction};
use crate::{Metrics, theme};
use flick_domain::{HostToUi, InputSource, SearchInputSnapshot, SurfaceEvent, UiInputKind, UiToHost};
use flick_plugin_ui_gpui::col;
use flick_plugin_ui::NativeSurfaceRegistry;
use flick_plugin_ui_gpui::SurfaceSearchEvent;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    AppContext, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, Styled, Subscription, Task, WeakEntity, Window, component,
    div, px,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

mod native_surface;
mod search_mode;
mod surface_mode;

// 缓存过期判定只被原生内核与测试使用，这里为测试路径转出。
#[cfg(test)]
pub(crate) use native_surface::native_slot_is_stale;

/// 搜索面板视图，持有纯状态 + 输入实体 + 焦点 + 通道。
pub struct PanelView {
    pub(crate) panel_state: AppState,
    pub(crate) metrics_snapshot: Metrics,
    search_input: Entity<InputState>,
    /// 当前搜索框占位文字；用于避免每帧重复 set_placeholder。
    search_placeholder: String,
    focus: FocusHandle,
    /// 输入框自身的焦点句柄（打开即聚焦 / 失焦隐藏 / 重新显示时再聚焦）。
    input_focus: FocusHandle,
    pub(crate) host_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级宿主泵销毁本窗口（隐藏时用；避免在窗口自身的焦点/更新帧内直接
    /// `remove_window`，否则会触发 "scheduling follow-up frame ... window not found"）。
    hide_tx: mpsc::UnboundedSender<()>,
    /// 内嵌 Surface 的「请关掉我」：共享视图回调的是窗口句柄，这里把它转成
    /// 上面那条隐藏请求（面板内嵌时窗口就是面板本身）。
    surface_close_tx: mpsc::UnboundedSender<gpui_kit::AnyWindowHandle>,
    /// 请求应用级泵把 Surface 分离成独立窗口：携带内容快照、会话与当前主题。
    detach_tx: mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
    /// 主题变更广播：通知应用级泵同步所有独立窗口。
    theme_tx: mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
    _subscriptions: Vec<Subscription>,
    /// 请求应用级泵打开/激活独立主页窗口。
    home_tx: mpsc::UnboundedSender<crate::HomeOpenRequest>,
    _debounce: Option<Task<()>>,
    /// 开框后延迟重试读取剪贴板的任务（部分 Wayland compositor 要等窗口获得焦点后才能读）。
    _clipboard_import: Option<Task<()>>,
    /// 上一轮 `panel.visible`，用于检测「可见 -> 隐藏」跃迁（只发一次销毁请求）。
    was_visible: bool,
    /// 分离窗口进行中：抑制面板隐藏时发给宿主的 `SurfaceClosed`
    /// （会话已转交给独立窗口，不能被当作已关闭）。
    suppress_surface_closed: bool,
    /// 面板拖动起点（overlay 内坐标）。
    drag_origin: Option<(f32, f32)>,
    /// 面板相对默认位置的偏移（overlay 内拖动）。
    panel_offset: (f32, f32),
    /// 当前搜索框的文件/图片附件（文本不重复存附件）。
    attachments: Attachments,
    /// 应用级剪贴板观察器（窗口重建后仍可用）。
    clipboard_watch: ClipboardWatch,
    /// 从 `on_paste`/`on_drop` 闭包回到视图的弱引用。
    weak_self: WeakEntity<PanelView>,
    /// 文本粘贴标记：由 `Input::on_paste` 设置，随后 `InputEvent::Change` 消费。
    paste_text_pending: Rc<Cell<bool>>,
    /// 原生 Surface 注册表（由宿主启动时注入）。
    native_surfaces: Arc<NativeSurfaceRegistry>,
    /// 面板内正在显示的那张 Surface：由共享视图 `flick_plugin_ui_gpui::DetachedSurfaceView`
    /// 渲染，这里只记住「是哪张会话、哪个实体」。
    ///
    /// 面板与独立窗口用的是同一份 Surface 视图代码，所以这里不再另存原生视图、
    /// 搜索同步状态或底栏内容——那些都在实体自己身上。
    open_surface: Option<OpenSurfaceView>,
    /// 上一次记录过的面板高度，用于排查「Surface 打开后高度不对」。
    last_panel_h: f32,
    /// 「正在执行…」占位是否已「解锁」显示。慢调用超过阈值才置真，避免每次
    /// 点击快速动作都闪一帧占位行。
    running_row_armed: bool,
    /// 上一次 dispatch 时观察到的活动调用 id，用于检测调用起止并调度/取消阈值计时。
    last_active_invocation: Option<flick_domain::InvocationId>,
    /// 占位行延迟显示的计时任务（调用结束或下次调用时 drop 取消）。
    _running_task: Option<Task<()>>,
}

/// 面板里正在显示的那张 Surface。
///
/// 视图本身是共享库里的 `DetachedSurfaceView`——独立窗口用的也是它，所以
/// 面板这边只记三件与「嵌在面板里」有关的事：是哪张会话、插件有没有接管
/// 搜索框、上一次推给它的搜索词（避免同一段文本重复投递）。
#[derive(Clone)]
pub(crate) struct OpenSurfaceView {
    pub(crate) session_id: flick_domain::SurfaceSessionId,
    pub(crate) entity: gpui_kit::Entity<flick_plugin_ui_gpui::DetachedSurfaceView>,
    /// 插件是否注册了搜索回调；决定面板搜索图标是「提交给插件」还是「回主页」。
    pub(crate) search_taken_over: bool,
    /// 上一次投递给插件的搜索文本。
    pub(crate) last_search: String,
}

impl PanelView {
    /// 创建窗口内容。宿主事件不再由本视图订阅通道，而是由 `lib.rs` 的事件泵通过
    /// [`PanelView::on_host`] 转发（这样窗口销毁后事件泵仍存活，可再开新窗口）。
    pub(crate) fn new(
        host_tx: mpsc::UnboundedSender<UiToHost>,
        hide_tx: mpsc::UnboundedSender<()>,
        surface_close_tx: mpsc::UnboundedSender<gpui_kit::AnyWindowHandle>,
        detach_tx: mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
        theme_tx: mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
        home_tx: mpsc::UnboundedSender<crate::HomeOpenRequest>,
        clipboard_watch: ClipboardWatch,
        config: crate::ShellConfig,
        native_surfaces: Arc<NativeSurfaceRegistry>,
        plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak_self = cx.entity().downgrade();
        let paste_text_pending = Rc::new(Cell::new(false));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索"));
        let focus = cx.focus_handle();
        // 输入框自身的焦点句柄：既用于「打开即聚焦」，也用于失焦隐藏（blur→hide）。
        let input_focus = search_input.focus_handle(cx);

        let input_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    // 自定义搜索框的 Surface 先收事件：插件接管后这条输入不再
                    // 参与动作搜索（否则文件搜索的词会被同时拿去查动作）。
                    let taken_over = this
                        .dispatch_native_search(SurfaceSearchEvent::Changed { text: &text }, cx);
                    let cleared = text.is_empty() && !this.panel_state.panel.query.is_empty();
                    if cleared && this.surface_search_taken_over() {
                        this.dispatch_native_search(SurfaceSearchEvent::Cleared, cx);
                    }
                    if this.paste_text_pending.replace(false) {
                        // 粘贴进来的整段文字默认全选，用户可直接输入替换或按
                        // Backspace/Delete 一次清空。
                        state.update(cx, |state, cx| state.select_all(window, cx));
                        if taken_over {
                            return;
                        }
                        this.dispatch(
                            UiEvent::InputCaptured(SearchInputSnapshot::text(
                                text,
                                InputSource::Paste,
                            )),
                            window,
                            cx,
                        );
                    } else if !taken_over {
                        this.dispatch(UiEvent::InputChanged(text), window, cx);
                    } else {
                        // 插件消费了这次输入：仍同步一份到 `app_state.panel.query`，
                        // 供作用域身份区、Surface 重开时恢复文本等宿主侧逻辑使用，
                        // 但不再触发搜索。
                        this.panel_state.panel.query = text;
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let text = state.read(cx).value().to_string();
                    if this
                        .dispatch_native_search(SurfaceSearchEvent::Submitted { text: &text }, cx)
                    {
                        return;
                    }
                    this.dispatch(UiEvent::Submitted, window, cx);
                }
                _ => {}
            },
        );

        let mut app_state = AppState::new(config.theme).with_plugin_data(plugin_data.clone());
        // 结果条数上限、自动清空窗口、最近使用开关与自动粘贴窗口都来自设置系统，
        // 启动时由守护进程经 `ShellConfig` 注入。
        app_state.panel.set_result_limit(config.result_limit);
        app_state.panel.set_autoclear(config.autoclear);
        app_state.show_recent = config.show_recent;
        app_state.auto_paste = config.autopaste;
        let mut view = Self {
            panel_state: app_state,
            metrics_snapshot: Metrics::default(),
            search_input,
            search_placeholder: "搜索".to_string(),
            focus,
            input_focus: input_focus.clone(),
            host_tx,
            hide_tx,
            surface_close_tx,
            detach_tx,
            theme_tx,
            home_tx,
            _subscriptions: vec![input_sub],
            open_surface: None,
            last_panel_h: 0.0,
            running_row_armed: false,
            last_active_invocation: None,
            _running_task: None,
            _debounce: None,
            _clipboard_import: None,
            was_visible: false,
            suppress_surface_closed: false,
            drag_origin: None,
            panel_offset: (0.0, 0.0),
            attachments: Attachments::default(),
            clipboard_watch,
            weak_self,
            paste_text_pending,
            native_surfaces,
        };
        // 打开即聚焦输入框，用户可直接输入。
        window.focus(&input_focus, cx);
        // 演示/自检钩子：设置 FLICK_GPUI_DEMO_QUERY 时启动即模拟一次输入，便于截图结果态。
        if let Ok(q) = std::env::var("FLICK_GPUI_DEMO_QUERY") {
            if !q.is_empty() {
                view.dispatch(UiEvent::InputChanged(q), window, cx);
            }
        }
        view
    }

    /// 把焦点交给搜索输入框（被宿主事件泵在窗口显示后调用）。
    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.input_focus, cx);
    }

    /// 主题广播入口：更新本地主题并重绘（由应用级泵调用）。
    pub fn set_theme(&mut self, theme: flick_domain::theme::ThemeSnapshot, cx: &mut Context<Self>) {
        self.panel_state.theme = theme;
        // 内嵌的 Surface 视图自己收主题：它和独立窗口是同一个实体类型，主题
        // 写法只有一份（`DetachedSurfaceView::set_theme`）。
        if let Some(surface) = self.open_surface.as_ref() {
            let surface = surface.entity.clone();
            let theme = self.panel_state.theme.clone();
            surface.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// 接收一条宿主事件（由 `lib.rs` 的事件泵转发），进入正常 dispatch 流程。
    pub fn on_host(&mut self, event: HostToUi, window: &mut Window, cx: &mut Context<Self>) {
        let showing = matches!(&event, HostToUi::ShowSearchPanel { .. });
        let was_visible = self.panel_state.panel.visible;
        self.dispatch(UiEvent::Host(event), window, cx);
        // 每次从隐藏状态重新打开面板时都检查一次最近 5 秒剪贴板；
        // 不能只在 `AppView::new` 做，因为 demo/复用窗口可能保持同一视图实例。
        if showing && !was_visible {
            self.schedule_clipboard_import(window, cx);
        }
    }

    /// 先立即尝试读取剪贴板；若窗口尚未获得焦点导致读不到，再延迟重试一次。
    fn schedule_clipboard_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.try_import_recent_clipboard(window, cx) {
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.try_import_recent_clipboard(window, cx);
            });
        });
        self._clipboard_import = Some(task);
    }

    /// 应用完整输入快照：同步受控 Input 文本，再进入统一的 dispatch 流程。
    fn apply_captured_input(
        &mut self,
        snapshot: SearchInputSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 文件/图片以附件 chip 展示，输入框保持空白，避免重复显示 file:// URI；
        // 只有文本快照才同步到受控 Input。
        let input_text = if snapshot.kind == UiInputKind::Text {
            snapshot.text.clone()
        } else {
            String::new()
        };
        self.set_input_text(input_text, window, cx);
        self.dispatch(UiEvent::InputCaptured(snapshot), window, cx);
    }

    /// 同步受控输入框文本并全选；用于程序性带入（非用户键入），方便一键替换/删除。
    fn set_input_text(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |state, input_cx| {
            state.set_value(text, window, input_cx);
            state.select_all(window, input_cx);
        });
    }

    /// 附件存在且输入框为空时，Backspace/Delete 清空附件（图片/文件 chip）。
    fn on_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 统一搜索框：不可搜索的 Surface 下不接受附件操作。
        if search_disabled(&self.panel_state) {
            return;
        }
        let key = event.keystroke.key.as_str();
        if (key == "backspace" || key == "delete")
            && !self.attachments.is_empty()
            && self.search_input.read(cx).value().is_empty()
        {
            self.attachments = Attachments::default();
            self.dispatch(UiEvent::InputChanged(String::new()), window, cx);
            cx.stop_propagation();
        }
    }

    /// 开窗时若剪贴板在配置窗口内变化，自动带入并立刻触发路由。
    ///
    /// `window` 为零表示用户关闭了自动粘贴：**完全不读剪贴板**。
    fn try_import_recent_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let autopaste = self.panel_state.auto_paste;
        if autopaste.is_zero() {
            return false;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let now = std::time::Instant::now();
        self.clipboard_watch.observe(&item, now);
        // 这里只关心「窗口内有没有变化」，不读 fingerprint / changed_at。
        if self.clipboard_watch.recent_at(now, autopaste).is_none() {
            return false;
        }
        let Some(snapshot) = snapshot_from_clipboard_item(&item, InputSource::ClipboardRecent)
        else {
            return false;
        };
        let input_text = if snapshot.kind == UiInputKind::Text {
            snapshot.text.clone()
        } else {
            String::new()
        };
        self.set_input_text(input_text, window, cx);
        self.dispatch(UiEvent::InputCaptured(snapshot), window, cx);
        true
    }

    /// 外部路径拖入：转为文件快照并同步输入。
    fn apply_dropped_paths(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 统一搜索框：不可搜索的 Surface 下不接受拖放附件。
        if search_disabled(&self.panel_state) {
            return;
        }
        let Some(snapshot) = snapshot_from_paths(paths, InputSource::DragDrop) else {
            return;
        };
        self.apply_captured_input(snapshot, window, cx);
    }

    pub(crate) fn dispatch(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 输入控件自己驱动的文本已经是最新的，不需要回写，也避免打断输入法。
        let from_input = matches!(&event, UiEvent::InputChanged(_) | UiEvent::InputCaptured(_));
        match &event {
            UiEvent::InputCaptured(snapshot) => self.attachments.replace(snapshot),
            // 用户开始手动键入时，立即清空自动带入/粘贴的附件，source 由 presenter
            // 同步切回 Manual；键入内容不再因为看起来像路径而变成 Files。
            UiEvent::InputChanged(_) => self.attachments = Attachments::default(),
            _ => {}
        }
        let effects = self.panel_state.update(event);
        self.track_running_row(window, cx);
        // 搜索框占位文字：搜索模式的作用域提示优先，其次跟随已打开的 Surface 声明。
        let desired = match self.panel_state.panel.search_mode() {
            Some(mode) => mode.placeholder.clone(),
            None => desired_placeholder(self.panel_state.panel.opened_surface()),
        };
        if desired != self.search_placeholder {
            self.search_input.update(cx, |state, cx| {
                state.set_placeholder(desired.clone(), window, cx);
            });
            self.search_placeholder = desired;
        }
        // 进入搜索模式会预填文本、退出会清空，两者都绕过了输入控件，这里补同步。
        if !from_input {
            let desired_value = self.panel_state.panel.query.clone();
            if self.search_input.read(cx).value().as_ref() != desired_value {
                self.search_input.update(cx, |state, cx| {
                    state.set_value(desired_value, window, cx);
                });
            }
        }

        self.apply(effects, window, cx);
        // 面板已隐藏时窗口即将被应用级泵销毁，不再为它 resize/调度下一帧，
        // 避免对「已删除窗口」调度帧引发 "window not found"。
        if self.panel_state.panel.visible {
            cx.notify();
        }
    }

    /// 检测活动调用起止，并为「正在执行…」占位行做延迟解锁：
    /// - 新调用开始：先置未解锁（不显示），调度阈值计时；调用在阈值内完成则不显示。
    /// - 计时到点且该调用仍在进行：解锁显示占位并重绘。
    /// - 调用结束：立即复位并取消计时。
    fn track_running_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.panel_state.panel.active_invocation;
        if active == self.last_active_invocation {
            return;
        }
        self.last_active_invocation = active;
        // 换调用或结束：先撤销解锁、丢弃旧的计时任务。
        self.running_row_armed = false;
        self._running_task = None;
        if let Some(id) = active {
            let task = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(RUNNING_ROW_DELAY_MILLIS))
                    .await;
                let _ = this.update_in(cx, |this, _window, cx| {
                    // 到点时若仍是同一调用在进行，才解锁显示占位。
                    if this.panel_state.panel.active_invocation == Some(id) {
                        this.running_row_armed = true;
                        cx.notify();
                    }
                });
            });
            self._running_task = Some(task);
        }
    }

    fn apply(&mut self, effects: Vec<Effect>, window: &mut Window, cx: &mut Context<Self>) {
        for effect in effects {
            match effect {
                Effect::Send(message) => {
                    // 分离时面板隐藏会由 presenter 追加 SurfaceClosed；但会话已转交
                    // 独立窗口，这里抑制该消息，避免运行时误关会话。
                    if self.suppress_surface_closed
                        && matches!(&message, UiToHost::Surface(SurfaceEvent::Closed { .. }))
                    {
                        continue;
                    }
                    let _ = self.host_tx.send(message);
                }
                Effect::StartDebounce { revision } => {
                    let task = cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(DEBOUNCE_MILLIS))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.dispatch(UiEvent::DebounceElapsed { revision }, window, cx);
                        });
                    });
                    self._debounce = Some(task); // 旧任务 drop 即取消
                }
                Effect::Quit => {
                    cx.quit();
                }
                Effect::Detach(payload) => {
                    let _ = self.detach_tx.send((payload, self.panel_state.theme.clone()));
                }
                // Task 5：OpenHome 由应用泵创建/激活独立主页窗口。
                Effect::OpenHome(tab) => {
                    let _ = self.home_tx.send(crate::HomeOpenRequest { tab });
                }
            }
        }
        // 「隐藏即销毁窗口」模型：但销毁动作不能在本窗口的更新帧里同步执行——失焦等场景下
        // 同步 `remove_window` 会让 gpui 继续为已删除窗口调度下一帧，报
        // "scheduling follow-up frame ... window not found"。因此这里只发一次“请销毁”信号，
        // 由应用级宿主泵在窗口更新之外统一销毁（与快捷键/esc 隐藏走同一条路径）。
        let now_visible = self.panel_state.panel.visible;
        if self.was_visible && !now_visible {
            // 面板隐藏时立即释放插件自绘视图，不等窗口销毁、也不依赖下一帧渲染。
            self.release_native_surface();
            let _ = self.hide_tx.send(());
        }
        self.was_visible = now_visible;
    }

    fn on_hide_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        let event = if self.panel_state.panel.opened_surface().is_some() {
            UiEvent::SurfaceBack
        } else {
            UiEvent::EscapePressed
        };
        self.dispatch(event, window, cx);
    }

    fn on_overlay_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((ox, oy)) = self.drag_origin else {
            return;
        };
        let x: f32 = ev.position.x.into();
        let y: f32 = ev.position.y.into();
        self.panel_offset.0 += x - ox;
        self.panel_offset.1 += y - oy;
        self.drag_origin = Some((x, y));
        cx.notify();
    }

    fn on_select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(UiEvent::SelectionDown, window, cx);
    }

    fn on_select_prev(&mut self, _: &SelectPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(UiEvent::SelectionUp, window, cx);
    }

    fn on_detach_surface(
        &mut self,
        _: &DetachSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effects = self.panel_state.update(UiEvent::DetachRequested);
        let should_detach = effects.iter().any(|e| matches!(e, Effect::Detach(_)));
        self.apply(effects, window, cx);
        if should_detach {
            // 面板隐藏 + 通知 daemon（与 Esc 相同路径），但抑制 SurfaceClosed：
            // 会话转交独立窗口，不能当作已关闭。
            self.suppress_surface_closed = true;
            self.dispatch(UiEvent::EscapePressed, window, cx);
            self.suppress_surface_closed = false;
        }
    }

    /// 释放面板里正在显示的 Surface 视图。
    ///
    /// Surface 会话结束、切换到其它 Surface 或面板隐藏时调用；否则插件自绘的
    /// 实体树会一直挂在面板视图上，直到窗口销毁才释放。
    fn release_native_surface(&mut self) {
        if let Some(surface) = self.open_surface.take() {
            // 底栏、搜索框接管状态都长在实体上，随实体一起走，这里没有要清的副本。
            drop(surface.entity);
            crate::mem_trace("native_surface_released");
        }
    }

    /// 应用来自宿主的「结果条数上限」变更（设置热更新）。
    pub(crate) fn set_result_limit(&mut self, limit: usize, cx: &mut Context<Self>) {
        self.panel_state.panel.set_result_limit(limit);
        cx.notify();
    }

    fn on_toggle_theme(
        &mut self,
        _: &ToggleThemeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dispatch(UiEvent::ToggleTheme, window, cx);
        // 同步切换 gpui-kit 组件的官方主题（Input 等颜色全取自该主题）。
        theme::apply_component_theme(&self.panel_state.theme, Some(window), cx);
        let _ = self.theme_tx.send(self.panel_state.theme.clone());
        // 持久化到设置系统：宿主写库成功后会广播 `ThemeChanged` 给所有窗口。
        let _ = self.host_tx.send(UiToHost::SetTheme {
            mode: self.panel_state.theme.mode.into(),
        });
    }
}

/// 渲染上下文：`render` 一次算出的、各模式共用的布局与样式值。
///
/// 面板的高度/位置依赖视口与拖动偏移，输入行与卡片样式每条渲染路径都要用；
/// 一次性算好再传给各模式，避免模式之间重复计算或各自采样视口。
pub(crate) struct PanelLayout {
    /// 视口宽度（面板绝对定位的基准）。
    pub(crate) viewport_width: f32,
    /// 面板内可滚动上限（搜索框 + 结果的可用高度）。
    pub(crate) search_max: f32,
    /// 面板卡片宽高。
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl PanelLayout {
    /// 无截面板：隐藏态渲染空根时使用。
    const EMPTY: Self = Self {
        viewport_width: 0.0,
        search_max: 0.0,
        width: 0.0,
        height: 0.0,
    };
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 隐藏态：不渲染任何东西（此时窗口通常已被 remove_window 销毁）。
        // 同时释放缓存的原生 Surface，避免其视图实体树随视图常驻内存。
        if !self.panel_state.panel.visible {
            self.release_native_surface();
            return self
                .render_overlay_root(PanelLayout::EMPTY, window, cx)
                .into_any_element();
        }
        let (ui, metrics) = theme::resolve(&self.panel_state.theme);
        let viewport = window.viewport_size();
        let layout = self.layout_for_viewport(viewport, &metrics);
        let (mut panel, ui) = self.render_panel_frame(&layout, ui, cx);
        // 统一搜索框（设计文档 §4.2）：输入行始终存在，按 Surface 是否可搜索禁用。
        panel = panel.child(self.render_search_row(&ui, cx));

        // 附件 chip 行：两种模式共用（粘贴/拖入的文件与图片）。
        if let Some(chips) = render_attachment_chips(&self.attachments, &ui, &metrics) {
            panel = panel.child(chips);
        }

        // 底栏可见时，卡片定高而内容可能不足：多余的高度交给这条弹簧吸收，
        // 而不是落到末尾的底栏上——底栏必须严格是 `footer_height`，文字才能
        // 在整条里垂直居中；放在内容之前也不会把内容与底栏之间的留白撑成两倍。
        if self.footer_visible() {
            panel = panel.child(
                div()
                    .w_full()
                    .flex_basis(px(0.0))
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_h(px(0.0)),
            );
        }

        // 模式分发：打开 Surface 时渲染 Surface 内容区，否则渲染搜索结果（或空态）。
        panel = if self.panel_state.panel.opened_surface().is_some() {
            self.render_surface_mode(&layout, &ui, panel, window, cx)
        } else {
            self.render_search_mode(&layout, &ui, panel, cx)
        };

        let mut root = self.render_overlay_root(layout, window, cx);
        root = root.child(panel);
        root.into_any_element()
    }
}

impl PanelView {
    /// 可见透明窗口根：无背景，桌面透出；面板按需挂载。
    ///
    /// 负责 overlay 级手势：点击面板外 = 关闭面板；拖动面板（记录偏移）；拖入外部文件。
    fn render_overlay_root(
        &mut self,
        _layout: PanelLayout,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id("flick-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            // 点击面板外的透明区域 = 关闭面板（layer-shell 全屏 overlay 需要自己处理点击外部）。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                    this.dispatch(UiEvent::WindowClosed, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(Self::on_overlay_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _window, _cx| {
                    this.drag_origin = None;
                }),
            )
            .on_drop::<ExternalPaths>({
                let weak = self.weak_self.clone();
                move |paths: &ExternalPaths, window, cx| {
                    let _ = weak.update(cx, |view, view_cx| {
                        view.apply_dropped_paths(paths.paths(), window, view_cx);
                    });
                }
            })
    }

    /// 按当前视口采样面板目标尺寸，并记录到 `last_panel_h`（尺寸排查日志）。
    ///
    /// 视口每帧重新采样：面板窗口「先按默认尺寸建窗、再由合成器 configure 成整屏」，
    /// 建窗瞬间的 `viewport_size` 可能还是默认值。只采样一次会让插件声明的高度
    /// 被错误夹取——同一个 `sized(800, 605)` 有时生效、有时底边被裁掉。
    fn layout_for_viewport(
        &mut self,
        viewport: gpui_kit::Size<gpui_kit::Pixels>,
        metrics_snapshot: &Metrics,
    ) -> PanelLayout {
        let search_max = crate::panel::search_layout::search_max_height(f32::from(viewport.height));
        // 两种模式的尺寸说的是完全不同的东西：
        // - 搜索模式：卡片本身就是整个界面，高度由内容决定（`desired_size_within`）；
        // - Surface 模式：内容区是共享视图画的，尺寸口径只在那一份里
        //   （`flick_plugin_ui_gpui::detached::detached_size`），这里按同一口径
        //   量出内容区，再加上面板自己的搜索行与卡片内边距。自己另算一套的话，
        //   同一张 Surface 嵌进来和拉出去会差几像素到几十像素。
        let (width, height) = if let Some(open) = self.panel_state.panel.opened_surface() {
            crate::panel::layout::embedded_surface_card_size(
                open,
                self.panel_state.current_surface_size(),
                (f32::from(viewport.width), search_max + crate::PANEL_TOP_MARGIN),
                metrics_snapshot,
            )
        } else {
            desired_size_within(
                &self.panel_state,
                metrics_snapshot,
                Some(ViewportLimit {
                    width: f32::from(viewport.width),
                    height: search_max,
                }),
            )
        };
        // 窗口与面板等大（不再留 1px 透明边），避免出现一圈「透明边框」。
        if (height - self.last_panel_h).abs() > f32::EPSILON {
            let surface = self
                .panel_state
                .panel
                .opened_surface()
                .map(|open| open.surface_id.as_str())
                .unwrap_or("<none>");
            let declared = self
                .panel_state
                .panel
                .opened_surface()
                .and_then(|open| open.geometry)
                .and_then(|position| position.size())
                .map(|size| size.height);
            tracing::debug!(
                panel_width = width,
                panel_height = height,
                search_max,
                surface,
                declared_height = ?declared,
                "面板尺寸已更新"
            );
            self.last_panel_h = height;
        }
        PanelLayout {
            viewport_width: f32::from(viewport.width),
            search_max,
            width,
            height,
        }
    }

    /// 卡片底边的垂直内边距：底栏可见时收紧为 0，底栏直接压在卡片底沿上。
    ///
    /// `padding_bottom` 是「内容区最后一行与卡片底边之间」的那道留白。有底栏时
    /// 底栏占住了那段，留白要挪到内容区与底栏之间（见 `footer_gap`），卡片底边
    /// 不能再留一份——否则底栏下面多出一截，文字被挤到分隔线附近，看着不居中。
    fn panel_padding_bottom(&self) -> f32 {
        if self.footer_visible() {
            0.0
        } else {
            self.metrics_snapshot.padding_bottom
        }
    }

    /// 内容区与底栏之间那条透明间隔的高度；底栏不可见时为 0。
    ///
    /// 卡片底边在有底栏时不再留白（见 `panel_padding_bottom`），这道留白整体
    /// 挪到内容区与底栏之间——只有一份，不叠加，所以结果区最后一行到分隔线的
    /// 距离始终是一个 `padding_bottom`。
    fn footer_gap(&self) -> f32 {
        if self.footer_visible() {
            self.metrics_snapshot.padding_bottom
        } else {
            0.0
        }
    }

    /// 当前画面是否带底栏。
    ///
    /// 搜索模式看搜索是否已落地（[`crate::panel::search_footer_visible`]）；
    /// 底栏内容与是否画出来都归 Surface 自己（共享视图），这里只回答搜索模式。
    ///
    /// 判据必须与布局（`panel::layout`）的口径对得上，否则窗口高度会和实际
    /// 渲染高度差一条底栏。
    pub(crate) fn footer_visible(&self) -> bool {
        if self.panel_state.panel.opened_surface().is_some() {
            // Surface 模式：底栏长在共享视图里，面板卡片不再叠一条。
            return false;
        }
        crate::panel::search_footer_visible(&self.panel_state.panel)
    }

    fn render_panel_frame(
        &mut self,
        layout: &PanelLayout,
        ui: theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> (gpui_kit::Stateful<gpui_kit::Div>, theme::UiTheme) {
        // 插件给的是窗口内绝对坐标（相对窗口左上角）；用户拖动偏移叠加其上。
        // 卡片用绝对定位：flex 居中与 `ml` 会互相影响，坐标会被放大/缩小。
        let drag = self.panel_offset;
        let position = self.panel_state.current_surface_position();
        let default_left = (layout.viewport_width - layout.width) / 2.0;
        let left = position.map_or(default_left, |(x, _)| x) + drag.0;
        let top = position.map_or(crate::PANEL_TOP_MARGIN, |(_, y)| y) + drag.1;

        let panel = div()
            .id("flick-panel")
            .flex()
            .flex_col()
            .w(px(layout.width))
            .h(px(layout.height))
            .absolute()
            .left(px(left))
            .top(px(top))
            .flex_none()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("FlickPanel")
            .on_action(cx.listener(Self::on_hide_panel))
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_prev))
            .on_action(cx.listener(Self::on_toggle_theme))
            // Backspace/Delete 在输入框为空时清空附件；输入框有文字时交给它自己处理。
            .capture_key_down(cx.listener(Self::on_capture_key_down))
            // ctrl-d 用捕获阶段绑定：先于聚焦的 Input 处理，避免输入框吞掉该快捷键。
            .capture_action(cx.listener(Self::on_detach_surface))
            // overlay 内拖动面板（layer-shell 全屏窗口不能移动，记录偏移即可）。
            // 输入区与结果区会 stop_propagation，避免在它们上面误触发拖动。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                    this.drag_origin = Some((ev.position.x.into(), ev.position.y.into()));
                    cx.stop_propagation();
                }),
            )
            // 搜索视图使用独立「搜索框」背景。
            .bg(col(ui.search_box_bg))
            .text_color(col(ui.text))
            .rounded(px(self.metrics_snapshot.radius_panel))
            // 卡片四周内边距统一为 `padding_h`，让输入区、结果区与面板四条边的
            // 距离完全一致。底栏可见时它压在底沿上：底边那份留白让给底栏，
            // 见 `panel_padding_bottom`。
            .px(px(self.metrics_snapshot.padding_h))
            .pt(px(self.metrics_snapshot.padding_h))
            .pb(px(self.panel_padding_bottom()))
            .border_1()
            .border_color(col(ui.search_box_border));
        (panel, ui)
    }

    /// 输入行：作用域身份区（可选）+ 关闭按钮（可选）+ 受控输入框 + 搜索/主页图标按钮。
    ///
    /// 两种模式共用：Surface 模式与搜索模式的区别只体现在「搜索框是否禁用」「左图标点击行为」
    /// 与身份区的退出事件上，这些都从 `app_state` 推导，不用另写一套输入区。
    fn render_search_row(
        &mut self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let search_disabled = search_disabled(&self.panel_state);
        let surface_identity = surface_display(&self.panel_state.panel);
        // 原生 Surface 接管了搜索框：点搜索图标改为向插件提交，不再回主页。
        let native_takes_search = self.surface_search_taken_over();
        // 搜索图标尺寸固定，按钮与输入框等高；搜索模式内兼作提交按钮
        // （点击 = 提交当前文本），其余情况打开主页。
        let search_icon_size = 32.0;
        // 独立实体句柄要在闭包里读搜索框文本（插件接手后点击 = 提交）。
        let input_for_click = self.search_input.clone();
        let search_icon_button = div()
            .id("flick-search-icon")
            .h(px(self.metrics_snapshot.input_height))
            .w(px(self.metrics_snapshot.input_height))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(self.metrics_snapshot.radius_input))
            .cursor_pointer()
            .hover(|style| style.bg(col(ui.hover_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if native_takes_search {
                        let text = input_for_click.read(cx).value().to_string();
                        this.dispatch_native_search(
                            SurfaceSearchEvent::Submitted { text: &text },
                            cx,
                        );
                    } else if this.panel_state.panel.search_mode().is_some() {
                        this.dispatch(UiEvent::Submitted, window, cx);
                    } else {
                        this.dispatch(UiEvent::OpenHome, window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(render_svg_masked(
                SEARCH_ICON,
                search_icon_size,
                theme::color_to_hsla(ui.text_muted),
            ));

        let search_input = Input::new(&self.search_input)
            .appearance(false)
            .rounded(px(self.metrics_snapshot.radius_input))
            .border_1()
            .border_color(col(ui.input_border))
            .bg(col(ui.input_bg))
            .text_color(col(ui.text))
            .cleanable(!search_disabled)
            .disabled(search_disabled)
            .with_size(component::Size::Large)
            .w_full()
            // 输入框左右内边距与面板 padding 使用同一 token。
            .px(px(self.metrics_snapshot.padding_h))
            .on_paste({
                let weak = self.weak_self.clone();
                let pending = Rc::clone(&self.paste_text_pending);
                move |item: &ClipboardItem, window, cx| {
                    let Some(snapshot) = snapshot_from_clipboard_item(item, InputSource::Paste)
                    else {
                        return false;
                    };
                    if snapshot.kind == UiInputKind::Text {
                        pending.set(true);
                        return false;
                    }
                    let _ = weak.update(cx, |view, view_cx| {
                        view.apply_captured_input(snapshot, window, view_cx);
                    });
                    true
                }
            });

        let mut row = div()
            .h(px(self.metrics_snapshot.input_height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none();
        // 输入框左侧的「作用域身份区」：搜索模式（动作缺参补参）优先，其次是
        // 打开中的 Surface。图标都来自插件注册时声明的 `PluginManifest.icon`
        //（经 `icon_cache` 解析），没有图标就退化为文字。点击 = 退出当前作用域。
        let identity: Option<(String, Option<String>, UiEvent)> =
            if let Some(mode) = self.panel_state.panel.search_mode() {
                Some((
                    mode.label.clone(),
                    mode.plugin_icon.clone(),
                    UiEvent::ExitSearchMode,
                ))
            } else if let Some((name, icon)) = surface_identity {
                Some((name, icon, UiEvent::CloseSurface))
            } else {
                None
            };
        if let Some((name, icon, exit_event)) = identity {
            let bytes = icon
                .as_deref()
                .and_then(|key| self.panel_state.icon_cache.get(key).cloned().flatten());
            let mut identity_chip = div()
                .id("flick-scope-identity")
                .h(px(28.0))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(col(ui.hover_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch(exit_event.clone(), window, cx);
                        cx.stop_propagation();
                    }),
                );
            identity_chip = match bytes {
                // 有插件图标：只画图标。
                Some(bytes) => identity_chip
                    .w(px(28.0))
                    .justify_center()
                    .child(render_svg_image(bytes.as_ref(), 16.0)),
                // 无图标：画作用域名称文字。
                None => identity_chip.px(px(10.0)).child(
                    Label::new(name)
                        .text_size(px(14.0))
                        .text_color(col(ui.text))
                        .truncate(),
                ),
            };
            row = row.child(identity_chip);
            // 关闭按钮放在身份区与输入框之间：放在输入框右侧容易和输入框
            // 内置的清空「×」混淆；Surface 模式下也承担「返回上一级」。
            let close_event = if self.panel_state.panel.search_mode().is_some() {
                UiEvent::ExitSearchMode
            } else {
                UiEvent::CloseSurface
            };
            row = row.child(
                div()
                    .id("flick-surface-close")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(col(ui.hover_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.dispatch(close_event.clone(), window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        Icon::new(IconName::Close)
                            .with_size(component::Size::Small)
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        // 输入框占满剩余宽度（不再为居中留出对称空白），首页入口图标跟在它后面。
        row = row.child(div().flex_1().min_w(px(0.0)).child(search_input));
        row = row.child(search_icon_button);
        div()
            .w_full()
            // 让输入区吞掉鼠标按下，避免点击输入框时触发窗口拖动。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(row)
            .into_any_element()
    }

    /// 内嵌 Surface 请求关闭自己：与连按 Esc / 返回是同一件事。
    ///
    /// 走 `UiEvent::SurfaceBack` 而不是直接改状态，是为了让返回栈、协调器确认
    /// 与 `SurfaceClosed` 消息都走原来那条路——插件关自己的窗口和用户按 Esc
    /// 在外壳看来应该是同一件事。
    #[allow(dead_code)]
    pub(crate) fn dispatch_close_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(UiEvent::SurfaceBack, window, cx);
    }

    /// 当前 Surface 是否接管了面板的搜索框（决定图标按钮是「提交给插件」还是「回主页」）。
    fn surface_search_taken_over(&self) -> bool {
        self.panel_state.panel.surface_search()
            && self.open_surface.as_ref().is_some_and(|s| s.search_taken_over)
    }
}
