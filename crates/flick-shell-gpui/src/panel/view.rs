use crate::clipboard_watch::ClipboardWatch;
use crate::panel::input_capture::{snapshot_from_clipboard_item, snapshot_from_paths};
use crate::panel::search_layout::{SECTION_GAP, build_result_sections, search_max_height};
use crate::panel::state::{AppState, search_disabled};
use crate::panel::widgets::{
    SEARCH_ICON, desired_placeholder, render_attachment_chips, render_svg_image, render_svg_masked,
    should_show_running_row,
};
use crate::panel::{
    Attachments, DEBOUNCE_MILLIS, DetachPayload, RUNNING_ROW_DELAY_MILLIS, ViewportLimit,
    desired_size_within, recent_section_visible, surface_display,
};
use crate::panel::{Effect, UiEvent};
use crate::view::{DetachSurface, HidePanel, SelectNext, SelectPrev, ToggleThemeAction};
use crate::{Metrics, theme};
use flick_domain::{
    ActionOutcome, HostToUi, InputSource, SearchInputSnapshot, UiInputKind, UiToHost,
};
use flick_ui::SurfaceStyle;
use flick_ui::col;
use flick_ui::native::{NativeSurface, NativeSurfaceRegistry};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, component, div, px,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// 搜索面板视图，持有纯状态 + 输入实体 + 焦点 + 通道。
pub struct PanelView {
    pub(crate) app_state: AppState,
    pub(crate) metrics: Metrics,
    input: Entity<InputState>,
    /// 当前搜索框占位文字；用于避免每帧重复 set_placeholder。
    search_placeholder: String,
    focus: FocusHandle,
    /// 输入框自身的焦点句柄（打开即聚焦 / 失焦隐藏 / 重新显示时再聚焦）。
    input_focus: FocusHandle,
    pub(crate) host_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级宿主泵销毁本窗口（隐藏时用；避免在窗口自身的焦点/更新帧内直接
    /// `remove_window`，否则会触发 "scheduling follow-up frame ... window not found"）。
    hide_tx: mpsc::UnboundedSender<()>,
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
    /// 当前已创建的原生 Surface 与其会话（会话变化时重建）。
    native: Option<(flick_domain::SurfaceSessionId, NativeSurface)>,
    /// 上一次推送给原生 Surface 的搜索文本。
    native_search: String,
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

impl PanelView {
    /// 创建窗口内容。宿主事件不再由本视图订阅通道，而是由 `lib.rs` 的事件泵通过
    /// [`PanelView::on_host`] 转发（这样窗口销毁后事件泵仍存活，可再开新窗口）。
    pub(crate) fn new(
        host_tx: mpsc::UnboundedSender<UiToHost>,
        hide_tx: mpsc::UnboundedSender<()>,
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索"));
        let focus = cx.focus_handle();
        // 输入框自身的焦点句柄：既用于「打开即聚焦」，也用于失焦隐藏（blur→hide）。
        let input_focus = input.focus_handle(cx);

        let input_sub = cx.subscribe_in(
            &input,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    if this.paste_text_pending.replace(false) {
                        // 粘贴进来的整段文字默认全选，用户可直接输入替换或按
                        // Backspace/Delete 一次清空。
                        state.update(cx, |state, cx| state.select_all(window, cx));
                        this.dispatch(
                            UiEvent::InputCaptured(SearchInputSnapshot::text(
                                text,
                                InputSource::Paste,
                            )),
                            window,
                            cx,
                        );
                    } else {
                        this.dispatch(UiEvent::InputChanged(text), window, cx);
                    }
                }
                InputEvent::PressEnter { .. } => {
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
            app_state,
            metrics: Metrics::default(),
            input,
            search_placeholder: "搜索".to_string(),
            focus,
            input_focus: input_focus.clone(),
            host_tx,
            hide_tx,
            detach_tx,
            theme_tx,
            home_tx,
            _subscriptions: vec![input_sub],
            native_search: String::new(),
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
            native: None,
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

    /// 释放缓存的原生 Surface 视图。
    ///
    /// Surface 会话结束、切换到其它 Surface 或面板隐藏时调用；否则插件自绘的实体树
    /// 会一直挂在面板视图上，直到窗口销毁才释放。
    fn release_native_surface(&mut self) {
        if self.native.is_some() {
            self.native = None;
            self.native_search.clear();
            crate::mem_trace("native_surface_released");
        }
    }

    /// 主题广播入口：更新本地主题并重绘（由应用级泵调用）。
    pub fn set_theme(&mut self, theme: flick_domain::theme::ThemeSnapshot, cx: &mut Context<Self>) {
        self.app_state.theme = theme;
        if let Some((_, native)) = self.native.as_ref() {
            let style = crate::detached::surface_style(&self.app_state.theme);
            if let Some(apply) = native.apply_theme_snapshot.as_ref() {
                apply(cx, &self.app_state.theme, &style);
            } else if let Some(apply) = native.apply_theme.as_ref() {
                apply(cx, self.app_state.theme.mode, &style);
            }
        }
        cx.notify();
    }

    /// 接收一条宿主事件（由 `lib.rs` 的事件泵转发），进入正常 dispatch 流程。
    pub fn on_host(&mut self, event: HostToUi, window: &mut Window, cx: &mut Context<Self>) {
        let showing = matches!(&event, HostToUi::ShowSearchPanel { .. });
        let was_visible = self.app_state.panel.visible;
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
        self.input.update(cx, |state, input_cx| {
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
        if search_disabled(&self.app_state) {
            return;
        }
        let key = event.keystroke.key.as_str();
        if (key == "backspace" || key == "delete")
            && !self.attachments.is_empty()
            && self.input.read(cx).value().is_empty()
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
        let autopaste = self.app_state.auto_paste;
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
        if search_disabled(&self.app_state) {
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
        let effects = self.app_state.update(event);
        self.track_running_row(window, cx);
        // 搜索框占位文字：搜索模式的作用域提示优先，其次跟随已打开的 Surface 声明。
        let desired = match self.app_state.panel.search_mode() {
            Some(mode) => mode.placeholder.clone(),
            None => desired_placeholder(self.app_state.panel.opened_surface()),
        };
        if desired != self.search_placeholder {
            self.input.update(cx, |state, cx| {
                state.set_placeholder(desired.clone(), window, cx);
            });
            self.search_placeholder = desired;
        }
        // 进入搜索模式会预填文本、退出会清空，两者都绕过了输入控件，这里补同步。
        if !from_input {
            let desired_value = self.app_state.panel.query.clone();
            if self.input.read(cx).value().as_ref() != desired_value {
                self.input.update(cx, |state, cx| {
                    state.set_value(desired_value, window, cx);
                });
            }
        }

        self.apply(effects, window, cx);
        // 面板已隐藏时窗口即将被应用级泵销毁，不再为它 resize/调度下一帧，
        // 避免对「已删除窗口」调度帧引发 "window not found"。
        if self.app_state.panel.visible {
            cx.notify();
        }
    }

    /// 检测活动调用起止，并为「正在执行…」占位行做延迟解锁：
    /// - 新调用开始：先置未解锁（不显示），调度阈值计时；调用在阈值内完成则不显示。
    /// - 计时到点且该调用仍在进行：解锁显示占位并重绘。
    /// - 调用结束：立即复位并取消计时。
    fn track_running_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.app_state.panel.active_invocation;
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
                    if this.app_state.panel.active_invocation == Some(id) {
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
                        && matches!(&message, UiToHost::SurfaceClosed { .. })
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
                    let _ = self.detach_tx.send((payload, self.app_state.theme.clone()));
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
        let now_visible = self.app_state.panel.visible;
        if self.was_visible && !now_visible {
            // 面板隐藏时立即释放插件自绘视图，不等窗口销毁、也不依赖下一帧渲染。
            self.release_native_surface();
            let _ = self.hide_tx.send(());
        }
        self.was_visible = now_visible;
    }

    fn on_hide_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        let event = if self.app_state.panel.opened_surface().is_some() {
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
        let effects = self.app_state.update(UiEvent::DetachRequested);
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

    /// 应用来自宿主的「结果条数上限」变更（设置热更新）。
    pub(crate) fn set_result_limit(&mut self, limit: usize, cx: &mut Context<Self>) {
        self.app_state.panel.set_result_limit(limit);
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
        theme::apply_component_theme(&self.app_state.theme, Some(window), cx);
        let _ = self.theme_tx.send(self.app_state.theme.clone());
        // 持久化到设置系统：宿主写库成功后会广播 `ThemeChanged` 给所有窗口。
        let _ = self.host_tx.send(UiToHost::SetTheme {
            mode: self.app_state.theme.mode.into(),
        });
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 隐藏态：不渲染任何东西（此时窗口通常已被 remove_window 销毁）。
        // 同时释放缓存的原生 Surface，避免其视图实体树随视图常驻内存。
        if !self.app_state.panel.visible {
            self.release_native_surface();
            return div().id("flick-root").size_full().into_any_element();
        }
        // 可见透明窗口根：无背景，桌面透出；面板按需挂载。
        let mut root = div()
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
            });

        let (ui, _metrics) = theme::resolve(&self.app_state.theme);
        // 视口每帧重新采样：面板窗口「先按默认尺寸建窗、再由合成器 configure 成整屏」，
        // 建窗瞬间的 `viewport_size` 可能还是默认值。只采样一次会让插件声明的高度
        // 被错误夹取——同一个 `sized(800, 605)` 有时生效、有时底边被裁掉。
        let viewport = window.viewport_size();
        let search_max = search_max_height(f32::from(viewport.height));
        // 插件可声明比搜索框更宽/更矮的内嵌面板；上限跟着真实屏幕走。
        let (target_w, target_h) = desired_size_within(
            &self.app_state,
            &self.metrics,
            Some(ViewportLimit {
                width: f32::from(viewport.width),
                height: search_max,
            }),
        );
        // 窗口与面板等大（不再留 1px 透明边），避免出现一圈「透明边框」。
        let panel_h = target_h;
        if (panel_h - self.last_panel_h).abs() > f32::EPSILON {
            let surface = self
                .app_state
                .panel
                .opened_surface()
                .map(|open| open.surface_id.as_str())
                .unwrap_or("<none>");
            let declared = self
                .app_state
                .panel
                .opened_surface()
                .and_then(|open| open.geometry)
                .and_then(|position| position.size())
                .map(|size| size.height);
            tracing::debug!(
                panel_width = target_w,
                panel_height = panel_h,
                search_max,
                surface,
                declared_height = ?declared,
                "面板尺寸已更新"
            );
            self.last_panel_h = panel_h;
        }
        // 插件给的是窗口内绝对坐标（相对窗口左上角）；用户拖动偏移叠加其上。
        // 卡片用绝对定位：flex 居中与 `ml` 会互相影响，坐标会被放大/缩小。
        let drag = self.panel_offset;
        let position = self.app_state.current_surface_position();
        let default_left = (f32::from(viewport.width) - target_w) / 2.0;
        let left = position.map_or(default_left, |(x, _)| x) + drag.0;
        let top = position.map_or(crate::PANEL_TOP_MARGIN, |(_, y)| y) + drag.1;

        let mut panel = div()
            .id("flick-panel")
            .flex()
            .flex_col()
            .w(px(target_w))
            .h(px(panel_h))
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
            .rounded(px(self.metrics.radius_panel))
            // 搜索视图的上下左右内边距统一为 `padding_h`，让输入区、结果区
            // 与面板四条边的距离完全一致。
            .p(px(self.metrics.padding_h))
            .border_1()
            .border_color(col(ui.search_box_border));
        // 顶部与结果到下边框使用同一 token，避免输入区离上边缘过远。
        // .pt(px(self.metrics.padding_bottom))
        // .pb(px(self.metrics.padding_h));

        // 统一搜索框（设计文档 §4.2）：按 `search_disabled` 分四态渲染。
        // 主页已拆分为独立窗口，这里始终渲染搜索框。
        let search_disabled = search_disabled(&self.app_state);
        let surface_identity = surface_display(&self.app_state.panel);
        // 搜索图标尺寸固定，按钮与输入框等高；搜索模式内兼作提交按钮
        // （点击 = 提交当前文本），其余情况打开主页。
        let search_icon_size = 32.0;
        let search_icon_button = div()
            .id("flick-search-icon")
            .h(px(self.metrics.input_height))
            .w(px(self.metrics.input_height))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(self.metrics.radius_input))
            .cursor_pointer()
            .hover(|style| style.bg(col(ui.hover_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if this.app_state.panel.search_mode().is_some() {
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

        let input = Input::new(&self.input)
            .appearance(false)
            .rounded(px(self.metrics.radius_input))
            .border_1()
            .border_color(col(ui.input_border))
            .bg(col(ui.input_bg))
            .text_color(col(ui.text))
            .cleanable(!search_disabled)
            .disabled(search_disabled)
            .with_size(component::Size::Large)
            .w_full()
            // 输入框左右内边距与面板 padding 使用同一 token。
            .px(px(self.metrics.padding_h))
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
            .h(px(self.metrics.input_height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none();
        // 输入框左侧的「作用域身份区」：搜索模式（动作缺参补参）优先，其次是
        // 打开中的 Surface。图标都来自插件注册时声明的 `PluginManifest.icon`
        //（经 `icon_cache` 解析），没有图标就退化为文字。点击 = 退出当前作用域。
        let identity: Option<(String, Option<String>, UiEvent)> =
            if let Some(mode) = self.app_state.panel.search_mode() {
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
                .and_then(|key| self.app_state.icon_cache.get(key).cloned().flatten());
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
            let close_event = if self.app_state.panel.search_mode().is_some() {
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
        row = row.child(div().flex_1().min_w(px(0.0)).child(input));
        row = row.child(search_icon_button);
        panel = panel.child(
            div()
                .w_full()
                // 让输入区吞掉鼠标按下，避免点击输入框时触发窗口拖动。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(row),
        );

        if let Some(chips) = render_attachment_chips(&self.attachments, &ui, &self.metrics) {
            panel = panel.child(chips);
        }

        // 「最近使用」一节：无活动 Surface、且当前没有搜索结果时才渲染。
        if recent_section_visible(
            &self.app_state.panel,
            self.app_state.show_recent,
            &self.app_state.recent,
        ) {
            if let Some(row) = self.render_recent_row(&ui, cx) {
                panel = panel.child(row);
            }
        }

        // 仅覆盖主题颜色与行圆角；高度相关字段（pad/row_gap/line_height/
        // section_gap）保持 `SurfaceStyle::default()`，与 `app.rs` 中
        // `estimate_height(..., &SurfaceStyle::default())` 的估算口径一致。
        let surface_style = SurfaceStyle {
            panel_bg: ui.panel_bg.into(),
            surface: ui.surface.into(),
            text: ui.text.into(),
            text_muted: ui.text_muted.into(),
            border: ui.border.into(),
            primary: ui.selected_bg.into(),
            primary_fg: ui.selected_fg.into(),
            radius_row: self.metrics.radius_row,
            ..SurfaceStyle::default()
        };

        // 若存在活动 Surface，则内联渲染该 Surface 取代结果列表：面板高度已由
        // `desired_size` 按视口给足，Surface 区再 `flex_1` 占满剩余高度并自行滚动。
        if self.app_state.panel.opened_surface().is_some() {
            // 交互失败的错误提示（红色）显示在 Surface 顶部。
            if let Some(err) = self.app_state.surface_error().map(str::to_owned) {
                panel = panel.child(
                    div()
                        .w_full()
                        .pt(px(self.metrics.content_gap))
                        .text_color(col((220, 53, 69, 255)))
                        .child(Label::new(err)),
                );
            }
            // 优先使用原生工厂渲染；未注册则回退声明式。
            let native_key = self
                .app_state
                .panel
                .opened_surface()
                .and_then(|open| Some((open.plugin_id.clone()?, open.surface_id.clone())));
            // Surface 已关闭（回到搜索结果）或切换到别的 Surface 时，先释放旧的原生视图，
            // 否则实体树会残留在面板视图上。
            let cached_session = self.native.as_ref().map(|(session, _)| *session);
            if native_slot_is_stale(cached_session, self.app_state.panel.surface_session()) {
                self.release_native_surface();
            }
            let mut native_rendered: Option<AnyElement> = None;
            if let Some((plugin_id, surface_id)) = native_key {
                if let Some(factory) = self.native_surfaces.lookup(&plugin_id, &surface_id) {
                    let session = self.app_state.panel.surface_session();
                    let needs_create = match (&self.native, session) {
                        (Some((existing, _)), Some(current)) => *existing != current,
                        _ => true,
                    };
                    let mut params = std::collections::BTreeMap::new();
                    if let Some(open) = self.app_state.panel.opened_surface() {
                        params = open.params.clone();
                    }
                    let (from_plugin_id, from_surface_id) = self
                        .app_state
                        .panel
                        .opened_surface()
                        .map(|open| (open.from_plugin_id.clone(), open.from_surface_id.clone()))
                        .unwrap_or_default();
                    if needs_create {
                        let host_session = session;
                        let host_tx_close = self.host_tx.clone();
                        let host_tx_nav = self.host_tx.clone();
                        let host_tx_back = self.host_tx.clone();
                        let host_tx_notice = self.host_tx.clone();
                        // 内嵌形态的位置/尺寸都写进 `AppState`：位置把卡片放到
                        // 插件要求的左上角（拖动偏移仍单独累加），尺寸由
                        // `desired_size_within` 读取；任一变化都触发重排。
                        // 插件可能在自身 `render`/`create` 内请求几何，此时面板实体
                        // 正被借用，直接 `update` 会 panic，因此推迟到本轮 effect。
                        let resize_weak = self.weak_self.clone();
                        // 占位文字落到输入控件（独立实体）上，捕获它的句柄；
                        // defer 回调里经 `with_window(input.entity_id())` 找窗口。
                        let input_entity = self.input.clone();
                        let resize: Rc<dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>)> =
                            Rc::new(move |cx, position, size| {
                                let weak = resize_weak.clone();
                                cx.defer(move |cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if this.app_state.set_surface_geometry(position, size) {
                                            cx.notify();
                                        }
                                    });
                                });
                            });
                        let host = flick_ui::native::NativeSurfaceHost {
                            close: Rc::new(move |_cx| {
                                if let Some(session_id) = host_session {
                                    let _ =
                                        host_tx_close.send(UiToHost::SurfaceClosed { session_id });
                                }
                            }),
                            navigate: Rc::new(move |_cx, plugin_id, surface_id, params| {
                                if let Some(from_session_id) = host_session {
                                    let _ = host_tx_nav.send(UiToHost::SurfaceNavigate {
                                        from_session_id,
                                        plugin_id: plugin_id.to_string(),
                                        surface_id: surface_id.to_string(),
                                        params,
                                    });
                                }
                            }),
                            back: Rc::new(move |_cx| {
                                if let Some(from_session_id) = host_session {
                                    let _ = host_tx_back
                                        .send(UiToHost::SurfaceBack { from_session_id });
                                }
                            }),
                            resize,
                            notice: Rc::new(move |cx, message| {
                                // 插件可能在 `render` 内弹提示，此时面板实体与窗口都在
                                // 借用中；推迟到本轮 effect 再投递，避免重入。
                                let tx = host_tx_notice.clone();
                                let message = message.to_string();
                                cx.defer(move |_cx| {
                                    let _ = tx.send(UiToHost::Notice { message });
                                });
                            }),
                            set_search_placeholder: Rc::new(move |cx, placeholder| {
                                // 与 notice 同理：插件可能在 `render` 内调用，
                                // 推迟到本轮 effect 再写输入控件，避免在借用
                                // 面板实体时重入。输入控件是独立实体，其
                                // `EntityId` 唯一对应面板窗口，经
                                // `with_window` 拿到 `&mut Window`。
                                let input = input_entity.clone();
                                let placeholder = placeholder.to_string();
                                cx.defer(move |cx| {
                                    cx.with_window(input.entity_id(), |window, cx| {
                                        input.update(cx, |state, cx| {
                                            state.set_placeholder(placeholder, window, cx);
                                        });
                                    });
                                });
                            }),
                        };
                        let theme_snapshot =
                            flick_domain::theme::ThemeSnapshot::builtin(self.app_state.theme.mode);
                        let init = flick_ui::native::NativeSurfaceInit {
                            plugin_id: &plugin_id,
                            surface_id: &surface_id,
                            params: &params,
                            from_plugin_id: from_plugin_id.as_deref(),
                            from_surface_id: from_surface_id.as_deref(),
                            theme_snapshot: &theme_snapshot,
                            style: &surface_style,
                            host,
                            data: self.app_state.plugin_data.clone(),
                        };
                        let created = factory.create(init, cx);
                        if let Some(session) = session {
                            self.native = Some((session, created));
                        }
                        crate::mem_trace("native_surface_created");
                        self.native_search.clear();
                    }
                    if let Some((_, native)) = &self.native {
                        if self.native_search != self.app_state.panel.query {
                            if let Some(push) = &native.push_search {
                                push(cx, &self.app_state.panel.query);
                            }
                            self.native_search = self.app_state.panel.query.clone();
                        }
                        native_rendered = Some(native.view.clone().into_any_element());
                    }
                }
            }
            if let Some(native) = native_rendered {
                panel = panel.child(
                    div()
                        .id("flick-native-surface")
                        .w_full()
                        // 占满搜索行以下剩余高度（面板高度已由 `desired_size` 给足），
                        // 否则固定 `max_h` 会让内容被面板 `overflow_hidden` 裁掉。
                        .flex_1()
                        .min_h(px(0.0))
                        // 插件自绘区域与搜索框共用圆角，并统一底色，
                        // 避免插件内部不透明背景在圆角处露出直角。
                        .rounded(px(self.metrics.radius_card))
                        .overflow_hidden()
                        .bg(col(ui.panel_bg))
                        .child(
                            div()
                                .id("flick-native-surface-scroll")
                                .w_full()
                                .h_full()
                                .overflow_y_scroll()
                                .pt(px(self.metrics.content_gap))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                                )
                                .child(native),
                        ),
                );
            } else {
                // 没有原生工厂时不再回退声明式渲染：统一显示不可用提示。
                panel = panel.child(
                    div()
                        .id("flick-surface-unavailable")
                        .w_full()
                        .min_h(px(120.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(self.metrics.radius_card))
                        .bg(col(ui.panel_bg))
                        .child(Label::new("页面不可用")),
                );
            }
        } else {
            let has_results = !self.app_state.panel.routes.is_empty()
                || self.app_state.panel.last_outcome.is_some();
            if self.running_row_armed
                && should_show_running_row(self.app_state.panel.active_invocation)
            {
                panel = panel.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .text_color(col(ui.text_muted))
                        .child(Label::new("正在执行…")),
                );
            } else if has_results {
                let results_max = (search_max - self.metrics.input_height).max(0.0);
                let mut results = div()
                    .id("flick-results")
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .w_full()
                    .max_h(px(results_max))
                    .overflow_y_scroll()
                    .pt(px(self.metrics.content_gap))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    );

                let sections = build_result_sections(&self.app_state.panel.routes);
                for section in &sections {
                    let block = match section.view {
                        flick_domain::SearchResultView::Grid => {
                            self.render_result_grid(section, &ui, cx)
                        }
                        flick_domain::SearchResultView::List => {
                            self.render_result_list(section, &ui, cx)
                        }
                    };
                    results = results.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(SECTION_GAP))
                            .child(self.render_section_header(&section.title, &ui))
                            .child(block),
                    );
                }

                // 兜底：已打开但 body 为空（故未走 Surface 渲染）时，
                // 不再输出 "Surface: {id}" 纯文本；按 spec §4.4 用
                // Badge("Surface") + Text(title 或 surface_id) 组合渲染。
                if let Some(open) = self.app_state.panel.opened_surface() {
                    let row = div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(px(self.metrics.radius_row))
                        .bg(col(ui.surface))
                        .text_color(col(ui.text_muted));
                    let label = open.surface_id.clone();
                    results = results.child(
                        row.flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .rounded_full()
                                    .px_2()
                                    .py_1()
                                    .bg(col(ui.text_muted))
                                    .text_color(col(ui.panel_bg))
                                    .child(Label::new("Surface")),
                            )
                            .child(div().child(Label::new(label))),
                    );
                } else if let Some(text) =
                    self.app_state
                        .panel
                        .last_outcome
                        .as_ref()
                        .and_then(|outcome| match outcome {
                            ActionOutcome::Data(value) => Some(format!("Result: {value}")),
                            // 通知由宿主发系统通知，面板里不再占一行。
                            ActionOutcome::Notice { .. } => None,
                            ActionOutcome::Error(error) => Some(format!("Error: {error}")),
                            ActionOutcome::Text(text) => Some(text.clone()),
                            ActionOutcome::Url(url) => Some(url.clone()),
                            ActionOutcome::File(file) => Some(file.display_name.clone()),
                            ActionOutcome::OpenSurface { .. } => {
                                unreachable!("OpenSurface 已由 opened_surface 分支处理")
                            }
                            ActionOutcome::NeedsInput { placeholder, .. } => {
                                Some(format!("需要输入：{placeholder}"))
                            }
                        })
                {
                    let row = div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(px(self.metrics.radius_row))
                        .bg(col(ui.surface))
                        .text_color(col(ui.text_muted));
                    results = results.child(row.child(Label::new(text)));
                }

                panel = panel.child(results);
            }
        }

        root = root.child(panel);
        root.into_any_element()
    }
}

/// 判断缓存的原生 Surface 视图是否已过期。
///
/// 过期条件：曾有缓存会话（`cached` 为 `Some`），但当前会话已关闭（`current` 为 `None`）
/// 或切换到了别的 Surface 会话。过期即应释放缓存，避免插件实体树随面板常驻内存。
pub(crate) fn native_slot_is_stale(
    cached: Option<flick_domain::SurfaceSessionId>,
    current: Option<flick_domain::SurfaceSessionId>,
) -> bool {
    matches!(cached, Some(cached) if Some(cached) != current)
}
