//! 渲染层：唯一接触 gpui/gpui-kit 的模块。
//!
//! 窗口本体是**全屏透明 overlay**（参考 `awari`），搜索面板只是绘制在顶部的圆角卡片。
//! 窗口尺寸固定为显示器大小，结果增减只改变卡片高度、不触发 `window.resize`，
//! 从而避免 Wayland 下 resize 引发的键盘/输入法焦点抖动。卡片可在 overlay 内拖动。
//!
//! 生命周期由上层（`lib.rs` 的宿主事件泵）驱动：每次收到 `HostToUi::ShowSearchPanel`
//! 才创建新窗口，收到 `HostToUi::HideSearchPanel` 或用户按 Esc / 点击面板外时
//! `remove_window` 销毁窗口。因此隐藏时没有窗口、不会在任务栏留图标；再次唤起是全新映射的窗口，GNOME
//! 会把新窗口带到前台，从而规避「后台应用无法抢焦点」的问题。

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flick_domain::{
    ActionOutcome, FileInput, HostToUi, ImageData, InputSource, SearchInputSnapshot,
    SurfaceEventKind, SurfaceNode, SurfaceOpen, UiInputKind, UiToHost,
};
use flick_ui::native::{NativeSurface, NativeSurfaceRegistry};
use flick_ui::render::{InputWidgetSpec, col, render_surface_with_inputs};
use flick_ui::style::SurfaceStyle;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;
use tokio::sync::mpsc;

use crate::app::{AppState, DEBOUNCE_MILLIS, DetachPayload, Effect, UiEvent};
use crate::clipboard_watch::ClipboardWatch;
use crate::home::{
    HOME_ABOUT_ROW_HEIGHT, HOME_ACTION_ROW_HEIGHT, HOME_BAR_ROW_HEIGHT, HOME_CHART_HEIGHT,
    HOME_NAV_ROW_HEIGHT, HOME_NAV_WIDTH, HOME_PADDING, HOME_ROW_HEIGHT, HOME_SETTING_ROW_HEIGHT,
    HomePage, PanelView, bar_segments, enum_index, format_size, overview_counters,
    parse_json_value, relative_time, secret_hint,
};
use crate::theme::{self, BUTTON_RADIUS, CARD_RADIUS, Metrics, ThemeMode};

actions!(
    flick_shell,
    [
        HidePanel,
        SelectNext,
        SelectPrev,
        ToggleThemeAction,
        DetachSurface,
        CloseDetached
    ]
);

/// 搜索面板视图，持有纯状态 + 输入实体 + 焦点 + 通道。
pub struct AppView {
    state: AppState,
    metrics: Metrics,
    /// 创建窗口时的显示器逻辑高度；用于把搜索结果视图限制在屏幕内。
    search_viewport_height: f32,
    input: Entity<InputState>,
    /// 当前搜索框占位文字；用于避免每帧重复 set_placeholder。
    search_placeholder: String,
    focus: FocusHandle,
    /// 输入框自身的焦点句柄（打开即聚焦 / 失焦隐藏 / 重新显示时再聚焦）。
    input_focus: FocusHandle,
    host_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级宿主泵销毁本窗口（隐藏时用；避免在窗口自身的焦点/更新帧内直接
    /// `remove_window`，否则会触发 "scheduling follow-up frame ... window not found"）。
    hide_tx: mpsc::UnboundedSender<()>,
    /// 请求应用级泵把 Surface 分离成独立窗口：携带内容快照、会话与当前主题。
    detach_tx: mpsc::UnboundedSender<(DetachPayload, ThemeMode)>,
    /// 主题变更广播：通知应用级泵同步所有独立窗口。
    theme_tx: mpsc::UnboundedSender<ThemeMode>,
    _subscriptions: Vec<Subscription>,
    /// Surface 内可编辑 Input/TextArea 的控件缓存，按节点 id 复用。
    widgets: HashMap<String, Entity<InputState>>,
    /// 各控件订阅的句柄，随视图存活。
    _widget_subs: Vec<Subscription>,
    /// 偏好设置页按 `SettingKey::qualified()` 缓存的文本输入控件，切页不重建。
    home_inputs: HashMap<String, Entity<InputState>>,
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
    weak_self: WeakEntity<AppView>,
    /// 文本粘贴标记：由 `Input::on_paste` 设置，随后 `InputEvent::Change` 消费。
    paste_text_pending: Rc<Cell<bool>>,
    /// 原生 Surface 注册表（由宿主启动时注入）。
    native_surfaces: Arc<NativeSurfaceRegistry>,
    /// 当前已创建的原生 Surface 与其会话（会话变化时重建）。
    native: Option<(flick_domain::SurfaceSessionId, NativeSurface)>,
    /// 上一次推送给原生 Surface 的搜索文本。
    native_search: String,
    /// 正在捕获快捷键的设置项（`SettingKey`）；`None` 表示不在捕获态。
    capturing_accelerator: Option<flick_domain::SettingKey>,
}

/// 搜索框附带的非文本内容。
#[derive(Default)]
struct Attachments {
    files: Vec<FileInput>,
    image: Option<ImageData>,
}

impl Attachments {
    /// 用完整快照替换附件；文本快照会清空附件。
    fn replace(&mut self, snapshot: &SearchInputSnapshot) {
        self.files = snapshot.files.clone();
        self.image = snapshot.image.clone();
    }

    /// 是否为空（决定是否需要 chip 行）。
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.image.is_none()
    }
}

impl AppView {
    /// 创建窗口内容。宿主事件不再由本视图订阅通道，而是由 `lib.rs` 的事件泵通过
    /// [`AppView::on_host`] 转发（这样窗口销毁后事件泵仍存活，可再开新窗口）。
    pub(crate) fn new(
        host_tx: mpsc::UnboundedSender<UiToHost>,
        hide_tx: mpsc::UnboundedSender<()>,
        detach_tx: mpsc::UnboundedSender<(DetachPayload, ThemeMode)>,
        theme_tx: mpsc::UnboundedSender<ThemeMode>,
        clipboard_watch: ClipboardWatch,
        config: crate::ShellConfig,
        native_surfaces: Arc<NativeSurfaceRegistry>,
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

        let mut app_state = AppState::new(config.theme);
        // 结果条数上限、自动清空窗口、最近使用开关与自动粘贴窗口都来自设置系统，
        // 启动时由守护进程经 `ShellConfig` 注入。
        app_state.panel.set_result_limit(config.result_limit);
        app_state.panel.set_autoclear(config.autoclear);
        app_state.show_recent = config.show_recent;
        app_state.autopaste = config.autopaste;
        let search_viewport_height = f32::from(window.viewport_size().height);
        let mut view = Self {
            state: app_state,
            metrics: Metrics::default(),
            search_viewport_height,
            input,
            search_placeholder: "搜索".to_string(),
            focus,
            input_focus: input_focus.clone(),
            host_tx,
            hide_tx,
            detach_tx,
            theme_tx,
            _subscriptions: vec![input_sub],
            widgets: HashMap::new(),
            _widget_subs: Vec::new(),
            home_inputs: HashMap::new(),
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
            native_search: String::new(),
            capturing_accelerator: None,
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
    pub fn set_theme(&mut self, theme: ThemeMode, cx: &mut Context<Self>) {
        self.state.theme = theme;
        if let Some((_, native)) = self.native.as_ref() {
            if let Some(apply) = native.apply_theme.as_ref() {
                let style = crate::detached::surface_style(theme);
                apply(cx, theme.into(), &style);
            }
        }
        cx.notify();
    }

    /// 接收一条宿主事件（由 `lib.rs` 的事件泵转发），进入正常 dispatch 流程。
    pub fn on_host(&mut self, event: HostToUi, window: &mut Window, cx: &mut Context<Self>) {
        let showing = matches!(&event, HostToUi::ShowSearchPanel { .. });
        let was_visible = self.state.panel.visible;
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
        // 快捷键捕获态优先：吞掉所有按键，Esc 退出不写入。
        if let Some(key) = self.capturing_accelerator.clone() {
            let keystroke = &event.keystroke;
            if keystroke.key == "escape" {
                self.capturing_accelerator = None;
                let _ = self
                    .host_tx
                    .send(UiToHost::SuspendShortcuts { suspended: false });
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if let Some(normalized) = accelerator_from_keystroke(keystroke) {
                let _ = self.host_tx.send(UiToHost::SetSetting {
                    key,
                    value: flick_domain::SettingValue::Accelerator(normalized),
                });
                self.capturing_accelerator = None;
                // SetSetting 与恢复绑定同走 ui_cmd 队列，顺序保证「先写库、再重绑」。
                let _ = self
                    .host_tx
                    .send(UiToHost::SuspendShortcuts { suspended: false });
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        // 统一搜索框：不可搜索的 Surface 下不接受附件操作。
        if crate::app::search_disabled(&self.state) {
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
        let autopaste = self.state.autopaste;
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
        let Some(snapshot) =
            crate::input_capture::snapshot_from_clipboard_item(&item, InputSource::ClipboardRecent)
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
        paths: &[std::path::PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 统一搜索框：不可搜索的 Surface 下不接受拖放附件。
        if crate::app::search_disabled(&self.state) {
            return;
        }
        let Some(snapshot) =
            crate::input_capture::snapshot_from_paths(paths, InputSource::DragDrop)
        else {
            return;
        };
        self.apply_captured_input(snapshot, window, cx);
    }

    fn dispatch(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match &event {
            UiEvent::InputCaptured(snapshot) => self.attachments.replace(snapshot),
            // 用户开始手动键入时，立即清空自动带入/粘贴的附件，source 由 presenter
            // 同步切回 Manual；键入内容不再因为看起来像路径而变成 Files。
            UiEvent::InputChanged(_) => self.attachments = Attachments::default(),
            _ => {}
        }
        let effects = self.state.update(event);
        // 搜索框占位文字跟随已打开的 Surface 声明；只在变化时写入控件。
        let desired = desired_placeholder(self.state.panel.opened_surface());
        if desired != self.search_placeholder {
            self.input.update(cx, |state, cx| {
                state.set_placeholder(desired.clone(), window, cx);
            });
            self.search_placeholder = desired;
        }
        self.apply(effects, window, cx);
        // 主页视图不渲染搜索框，但受控 `Input` 仍留着旧文本；面板状态里的查询
        // 已被清空，这里同步清掉控件，回到搜索视图时才是干净的初始态。
        if self.state.view == PanelView::Home && !self.input.read(cx).value().is_empty() {
            self.set_input_text(String::new(), window, cx);
        }
        // 面板已隐藏时窗口即将被应用级泵销毁，不再为它 resize/调度下一帧，
        // 避免对「已删除窗口」调度帧引发 "window not found"。
        if self.state.panel.visible {
            self.sync_surface_widgets(window, cx);
            cx.notify();
        }
    }

    /// 为当前 Surface 的 Input/TextArea 建立（或复用）可编辑控件，并在其未聚焦时
    /// 用内容里的值同步显示。控件事件翻译为 `UiToHost::SurfaceEvent` 上报宿主。
    fn sync_surface_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(content) = crate::app::active_surface(&self.state.panel).cloned() else {
            return;
        };
        let mut specs = Vec::new();
        collect_inputs(&content.body, &mut specs);
        for spec in specs {
            if !self.widgets.contains_key(&spec.id) {
                let placeholder = spec.placeholder.clone();
                let entity = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    if let Some(p) = &placeholder {
                        state = state.placeholder(p.clone());
                    }
                    state
                });
                self.widgets.insert(spec.id.clone(), entity.clone());
                let node_id = spec.id.clone();
                let sub =
                    cx.subscribe_in(&entity, window, move |this, state, event, _window, cx| {
                        match event {
                            InputEvent::Change => {
                                let text = state.read(cx).value().to_string();
                                if let Some(session_id) = this.state.panel.surface_session() {
                                    let _ = this.host_tx.send(UiToHost::SurfaceEvent {
                                        session_id,
                                        kind: SurfaceEventKind::TextChanged {
                                            node_id: node_id.clone(),
                                            text,
                                        },
                                    });
                                }
                            }
                            InputEvent::PressEnter { .. } => {
                                let text = state.read(cx).value().to_string();
                                if let Some(session_id) = this.state.panel.surface_session() {
                                    let _ = this.host_tx.send(UiToHost::SurfaceEvent {
                                        session_id,
                                        kind: SurfaceEventKind::Submitted {
                                            node_id: node_id.clone(),
                                            text,
                                        },
                                    });
                                }
                            }
                            _ => {}
                        }
                    });
                self._widget_subs.push(sub);
            }
            if let Some(entity) = self.widgets.get(&spec.id).cloned() {
                let desired = spec.value.clone();
                let w = &mut *window;
                entity.update(cx, |state, cx| {
                    if !state.focus_handle(cx).is_focused(w) {
                        state.set_value(desired.clone(), w, cx);
                    }
                });
            }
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
                    let _ = self.detach_tx.send((payload, self.state.theme));
                }
                Effect::HomeRefresh { delay_ms } => {
                    let delay = Duration::from_millis(delay_ms);
                    self._debounce = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.dispatch(UiEvent::RefreshHome, window, cx);
                        });
                    }));
                }
            }
        }
        // 「隐藏即销毁窗口」模型：但销毁动作不能在本窗口的更新帧里同步执行——失焦等场景下
        // 同步 `remove_window` 会让 gpui 继续为已删除窗口调度下一帧，报
        // "scheduling follow-up frame ... window not found"。因此这里只发一次“请销毁”信号，
        // 由应用级宿主泵在窗口更新之外统一销毁（与快捷键/esc 隐藏走同一条路径）。
        let now_visible = self.state.panel.visible;
        if self.was_visible && !now_visible {
            let _ = self.hide_tx.send(());
        }
        self.was_visible = now_visible;
    }

    fn on_hide_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        let event = if crate::app::active_surface(&self.state.panel).is_some() {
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
        let effects = self.state.update(UiEvent::DetachRequested);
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
        self.state.panel.set_result_limit(limit);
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
        let kit_mode = match self.state.theme {
            ThemeMode::Dark => gpui_kit::component::ThemeMode::Dark,
            ThemeMode::Light => gpui_kit::component::ThemeMode::Light,
        };
        gpui_kit::component::Theme::change(kit_mode, Some(window), cx);
        // Theme::change 会重置 window_radius/window_border；恢复窗口级圆角 26（卡片用一半 13，
        // 见 theme::Metrics::radius_panel）并隐藏 1px 窗口边框。
        gpui_kit::component::Theme::update(cx, |theme| {
            theme.window_radius = px(26.0);
            theme.colors.window_border.a = 0.0;
            // Theme::change 后同样恢复真实字体族（避免回退到不存在的 `.SystemUIFont`）。
            theme.font_family = crate::ui_font_family().into();
            theme.mono_font_family = crate::ui_mono_font_family().into();
        });
        let _ = self.theme_tx.send(self.state.theme);
        // 持久化到设置系统：宿主写库成功后会广播 `ThemeChanged` 给所有窗口。
        let _ = self.host_tx.send(UiToHost::SetTheme {
            mode: self.state.theme.into(),
        });
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 隐藏态：不渲染任何东西（此时窗口通常已被 remove_window 销毁）。
        if !self.state.panel.visible {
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

        let (ui, _metrics) = theme::resolve(self.state.theme);
        let search_max = crate::search_layout::search_max_height(self.search_viewport_height);
        let (_, target_h) =
            crate::app::desired_size_with_limit(&self.state, &self.metrics, Some(search_max));
        // 窗口与面板等大（不再留 1px 透明边），避免出现一圈「透明边框」。
        let panel_h = target_h;
        let has_body = crate::app::active_surface(&self.state.panel).is_some()
            || !self.state.panel.routes.is_empty()
            || self.state.panel.last_outcome.is_some()
            || !self.attachments.is_empty()
            || crate::app::recent_section_visible(&self.state);

        let mut panel = div()
            .id("flick-panel")
            .flex()
            .flex_col()
            .w(px(self.metrics.width))
            .h(px(panel_h))
            .mt(px(crate::PANEL_TOP_MARGIN + self.panel_offset.1))
            .ml(px(self.panel_offset.0))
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
            .bg(col(ui.panel_bg))
            .text_color(col(ui.text))
            .rounded(px(self.metrics.radius_panel))
            .px(px(self.metrics.padding_h));
        if has_body {
            panel = panel.pb(px(self.metrics.padding_bottom));
        }

        // 统一搜索框（设计文档 §4.2）：搜索视图下按 `search_disabled` 分四态渲染。
        // 主页视图整条不画，搜索框的进入/返回由主页自身的导航承担。
        if self.state.view == PanelView::Search {
            let search_disabled = crate::app::search_disabled(&self.state);
            let surface_identity = crate::app::surface_display(&self.state.panel);
            let icon_button = div()
                .id("flick-search-icon")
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
                    cx.listener(|this, _, window, cx| {
                        this.dispatch(UiEvent::OpenHome, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    Icon::new(IconName::Search)
                        .with_size(gpui_kit::component::Size::Small)
                        .text_color(col(ui.text_muted)),
                );

            let leading_button = match surface_identity {
                Some((name, icon)) => {
                    let mut button = div()
                        .id("flick-surface-plugin")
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
                            cx.listener(|this, _, window, cx| {
                                this.dispatch(UiEvent::SurfaceBack, window, cx);
                                cx.stop_propagation();
                            }),
                        );
                    let bytes = icon
                        .as_deref()
                        .and_then(|key| self.state.icon_cache.get(key).cloned().flatten());
                    button = match bytes {
                        Some(bytes) => button.w(px(28.0)).child(
                            Icon::new(IconName::Search)
                                .data(bytes.as_ref())
                                .with_size(gpui_kit::component::Size::Small)
                                .text_color(col(ui.text_muted)),
                        ),
                        None => button.px(px(10.0)).child(
                            Label::new(name)
                                .text_size(px(13.0))
                                .text_color(col(ui.text))
                                .truncate(),
                        ),
                    };
                    button
                }
                None => icon_button,
            };

            let input = Input::new(&self.input)
                .appearance(false)
                .cleanable(!search_disabled)
                .disabled(search_disabled)
                .with_size(gpui_kit::component::Size::Large)
                .w_full()
                .px(px(self.metrics.input_padding_h))
                .on_paste({
                    let weak = self.weak_self.clone();
                    let pending = Rc::clone(&self.paste_text_pending);
                    move |item: &ClipboardItem, window, cx| {
                        let Some(snapshot) = crate::input_capture::snapshot_from_clipboard_item(
                            item,
                            InputSource::Paste,
                        ) else {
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
                .child(leading_button);
            // 关闭按钮放在左侧搜索/插件按钮与输入框之间：放在输入框右侧
            // 容易和输入框内置的清空「×」混淆。
            if self.state.panel.opened_surface().is_some() {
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
                            cx.listener(|this, _, window, cx| {
                                this.dispatch(UiEvent::CloseSurface, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            Icon::new(IconName::Close)
                                .with_size(gpui_kit::component::Size::Small)
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
            row = row.child(div().flex_1().child(input));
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
        }

        if self.state.view == PanelView::Search {
            if let Some(chips) = render_attachment_chips(&self.attachments, &ui, &self.metrics) {
                panel = panel.child(chips);
            }
        }

        // 「最近使用」一节：搜索视图、无活动 Surface、且当前没有搜索结果时才渲染。
        if crate::app::recent_section_visible(&self.state) {
            if let Some(row) = self.render_recent_row(&ui, cx) {
                panel = panel.child(row);
            }
        }

        // 仅覆盖主题颜色与行圆角；高度相关字段（pad/row_gap/line_height/
        // section_gap）保持 `SurfaceStyle::default()`，与 `app.rs` 中
        // `estimate_height(..., &SurfaceStyle::default())` 的估算口径一致。
        let surface_style = SurfaceStyle {
            panel_bg: ui.panel_bg,
            surface: ui.surface,
            text: ui.text,
            text_muted: ui.text_muted,
            border: ui.border,
            primary: ui.selected_bg,
            primary_fg: ui.selected_fg,
            radius_row: self.metrics.radius_row,
            ..SurfaceStyle::default()
        };

        // 结果区 + 结果/通知行：整体限制在 results_max_height 内并可纵向滚动，
        // 避免行数超过 ~7 时溢出/裁切。若存在活动 Surface，则内联渲染该 Surface 取代结果列表。
        // 主页视图占据同一块主体区域，但渲染的是六页之一。
        if self.state.view == PanelView::Home {
            panel = panel.child(self.render_home(window, &ui, cx));
        } else if let Some(surface) = crate::app::active_surface(&self.state.panel).cloned() {
            // 交互失败的错误提示（红色）显示在 Surface 顶部。
            if let Some(err) = self.state.surface_error().map(str::to_owned) {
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
                .state
                .panel
                .opened_surface()
                .and_then(|open| Some((open.plugin_id.clone()?, open.surface_id.clone())));
            let mut native_rendered: Option<AnyElement> = None;
            if let Some((plugin_id, surface_id)) = native_key {
                if let Some(factory) = self.native_surfaces.lookup(&plugin_id, &surface_id) {
                    let session = self.state.panel.surface_session();
                    let needs_create = match (&self.native, session) {
                        (Some((existing, _)), Some(current)) => *existing != current,
                        _ => true,
                    };
                    let mut params = std::collections::BTreeMap::new();
                    if let Some(open) = self.state.panel.opened_surface() {
                        params = open.params.clone();
                    }
                    let (from_plugin_id, from_surface_id) = self
                        .state
                        .panel
                        .opened_surface()
                        .map(|open| {
                            (
                                open.from_plugin_id.clone(),
                                open.from_surface_id.clone(),
                            )
                        })
                        .unwrap_or_default();
                    if needs_create {
                        let host_session = session;
                        let host_tx_close = self.host_tx.clone();
                        let host_tx_nav = self.host_tx.clone();
                        let host_tx_back = self.host_tx.clone();
                        let host = flick_ui::native::NativeSurfaceHost {
                            close: Rc::new(move |_cx| {
                                if let Some(session_id) = host_session {
                                    let _ = host_tx_close.send(UiToHost::SurfaceClosed { session_id });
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
                                    let _ = host_tx_back.send(UiToHost::SurfaceBack { from_session_id });
                                }
                            }),
                        };
                        let theme_snapshot =
                            flick_domain::theme::ThemeSnapshot::builtin(self.state.theme.into());
                        let init = flick_ui::native::NativeSurfaceInit {
                            plugin_id: &plugin_id,
                            surface_id: &surface_id,
                            params: &params,
                            from_plugin_id: from_plugin_id.as_deref(),
                            from_surface_id: from_surface_id.as_deref(),
                            theme: self.state.theme.into(),
                            theme_snapshot: &theme_snapshot,
                            style: &surface_style,
                            catalog: None,
                            host,
                        };
                        let created = factory.create(init, cx);
                        if let Some(session) = session {
                            self.native = Some((session, created));
                        }
                        self.native_search.clear();
                    }
                    if let Some((_, native)) = &self.native {
                        if self.native_search != self.state.panel.query {
                            if let Some(push) = &native.push_search {
                                push(cx, &self.state.panel.query);
                            }
                            self.native_search = self.state.panel.query.clone();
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
                        // 插件自绘区域与搜索框共用圆角，并统一底色，
                        // 避免插件内部不透明背景在圆角处露出直角。
                        .rounded(px(CARD_RADIUS))
                        .overflow_hidden()
                        .bg(col(ui.panel_bg))
                        .child(
                            div()
                                .id("flick-native-surface-scroll")
                                .w_full()
                                .max_h(px(self.metrics.results_max_height()))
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
                let session = self.state.panel.surface_session();
                let host_tx = self.host_tx.clone();
                let events: Arc<dyn Fn(SurfaceEventKind) + Send + Sync> = Arc::new(move |kind| {
                    if let Some(session_id) = session {
                        let _ = host_tx.send(UiToHost::SurfaceEvent { session_id, kind });
                    }
                });
                // 可编辑控件来自缓存；缺失时 render 层退回只读样式。
                let widgets = &self.widgets;
                let input_widget = |spec: &InputWidgetSpec| {
                    widgets.get(spec.id).map(|entity| {
                        Input::new(entity)
                            .appearance(false)
                            .cleanable(true)
                            .with_size(gpui_kit::component::Size::Large)
                            .w_full()
                            .into_any_element()
                    })
                };
                let rendered =
                    render_surface_with_inputs(&surface, &surface_style, events, &input_widget);
                panel = panel.child(
                    div()
                        .id("flick-surface")
                        .w_full()
                        // 与搜索框共用 13px 圆角与不透明底色，插件自绘内容
                        // 不会再以直角贴住面板边缘。
                        .rounded(px(CARD_RADIUS))
                        .overflow_hidden()
                        .bg(col(ui.panel_bg))
                        .child(
                            div()
                                .id("flick-surface-scroll")
                                .w_full()
                                .max_h(px(self.metrics.results_max_height()))
                                .overflow_y_scroll()
                                .pt(px(self.metrics.content_gap))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                                )
                                .child(rendered),
                        ),
                );
            }
        } else {
            let has_results =
                !self.state.panel.routes.is_empty() || self.state.panel.last_outcome.is_some();
            if should_show_running_row(self.state.panel.active_invocation) {
                panel = panel.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .text_color(col(ui.text_muted))
                        .child(Label::new("正在执行…")),
                );
            } else if has_results {
                let results_max =
                    (crate::search_layout::search_max_height(self.search_viewport_height)
                        - self.metrics.input_height)
                        .max(0.0);
                let mut results = div()
                    .id("flick-results")
                    .flex()
                    .flex_col()
                    .gap(px(crate::search_layout::SECTION_GAP))
                    .w_full()
                    .max_h(px(results_max))
                    .overflow_y_scroll()
                    .pt(px(self.metrics.content_gap))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    );

                let sections =
                    crate::search_layout::build_result_sections(&self.state.panel.routes);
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
                            .gap(px(crate::search_layout::SECTION_GAP))
                            .child(self.render_section_header(&section.title, &ui))
                            .child(block),
                    );
                }

                // 兜底：已打开但 body 为空（故未走 Surface 渲染）时，
                // 不再输出 "Surface: {id}" 纯文本；按 spec §4.4 用
                // Badge("Surface") + Text(title 或 surface_id) 组合渲染。
                if let Some(open) = self.state.panel.opened_surface() {
                    let row = div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(px(self.metrics.radius_row))
                        .bg(col(ui.surface))
                        .text_color(col(ui.text_muted));
                    let label = open
                        .content
                        .title
                        .clone()
                        .unwrap_or_else(|| open.surface_id.clone());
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
                } else if let Some(outcome) = &self.state.panel.last_outcome {
                    let row = div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(px(self.metrics.radius_row))
                        .bg(col(ui.surface))
                        .text_color(col(ui.text_muted));
                    let text = match outcome {
                        ActionOutcome::Data(value) => format!("Result: {value}"),
                        ActionOutcome::Notice { message } => format!("Notice: {message}"),
                        ActionOutcome::Error(error) => format!("Error: {error}"),
                        ActionOutcome::Text(text) => text.clone(),
                        ActionOutcome::Url(url) => url.clone(),
                        ActionOutcome::File(file) => file.display_name.clone(),
                        ActionOutcome::OpenSurface { .. } => {
                            unreachable!("OpenSurface 已由 opened_surface 分支处理")
                        }
                        ActionOutcome::NeedsInput { placeholder, .. } => {
                            format!("需要输入：{placeholder}")
                        }
                    };
                    results = results.child(row.child(Label::new(text)));
                }

                panel = panel.child(results);
            }
        }

        root = root.child(panel);
        root.into_any_element()
    }
}

impl AppView {
    /// 主页整体：左侧导航 + 右侧内容。
    fn render_home(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("flick-home")
            .w_full()
            .flex_1()
            .flex()
            .flex_row()
            .gap(px(12.0))
            // 四边内边距保持一致：主页与面板顶部之间也留 16px。
            .p(px(HOME_PADDING))
            .child(self.render_home_nav(ui, cx))
            .child(self.render_home_content(window, ui, cx))
            .into_any_element()
    }

    /// 左侧导航：六项 + 选中态。
    fn render_home_nav(&self, ui: &theme::UiTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut nav = div()
            .id("flick-home-nav")
            .w(px(HOME_NAV_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0));
        for (index, page) in HomePage::all().into_iter().enumerate() {
            let selected = self.state.home.page == page;
            let (bg, fg) = if selected {
                (ui.selected_bg, ui.selected_fg)
            } else {
                ((0, 0, 0, 0), ui.text)
            };
            let mut row = div()
                .id(("flick-home-nav-row", index))
                .h(px(HOME_NAV_ROW_HEIGHT))
                .w_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .rounded(px(BUTTON_RADIUS))
                .cursor_pointer()
                .bg(col(bg))
                .text_color(col(fg))
                .child(Icon::new(page.icon()).with_size(gpui_kit::component::Size::Small))
                .child(Label::new(page.title()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch(UiEvent::SelectHomePage(page), window, cx);
                        cx.stop_propagation();
                    }),
                );
            if !selected {
                row = row.hover(|style| style.bg(col(ui.hover_bg)));
            }
            nav = nav.child(row);
        }
        nav.into_any_element()
    }

    /// 右侧内容区：标题行（返回箭头）+ 当前页面。
    fn render_home_content(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pb(px(8.0))
            .child(
                div()
                    .id("flick-home-back")
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(BUTTON_RADIUS))
                    .cursor_pointer()
                    .hover(|style| style.bg(col(ui.hover_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.dispatch(UiEvent::BackToSearch, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        Icon::new(IconName::ArrowLeft)
                            .with_size(gpui_kit::component::Size::Small)
                            .text_color(col(ui.text_muted)),
                    ),
            )
            .child(
                Label::new(self.state.home.page.title())
                    .text_size(px(16.0))
                    .text_color(col(ui.text)),
            );

        let body: AnyElement = if let Some(error) = &self.state.home.error {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Label::new(error.clone()).text_color(col(ui.text_muted)))
                .into_any_element()
        } else if self.state.home.snapshot.is_none() {
            div()
                .child(Label::new("正在加载…").text_color(col(ui.text_muted)))
                .into_any_element()
        } else {
            match self.state.home.page {
                HomePage::Overview => self.render_home_overview(ui, cx),
                HomePage::Plugins => self.render_home_plugins(ui),
                HomePage::Shortcuts => self.render_home_shortcuts(ui),
                HomePage::Actions => self.render_home_actions(ui),
                HomePage::Preferences => self.render_home_preferences(window, ui, cx),
                HomePage::About => self.render_home_about(ui),
            }
        };

        // 概览页已经由多张卡片组成；其余页面统一放进一张内容卡片，
        // 与参考设计的卡片底色、边框和 13px 圆角保持一致。
        let body = if self.state.home.page == HomePage::Overview {
            body
        } else {
            home_card(ui).child(body).into_any_element()
        };

        // `min_w(0)` 是关键：flex item 的 min-width 默认是 auto，内容固有宽度
        // （长设置说明、Enum 多 chip 行）会顶住父容器，让内容溢出面板右边界。
        div()
            .id("flick-home-content")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("flick-home-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }

    /// 概览：最近使用 + 统计卡片 + 磁盘条形图 + 备份入口。
    fn render_home_overview(&self, ui: &theme::UiTheme, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        let mut column = div().flex().flex_col().gap(px(12.0)).w_full();

        // 统计卡片
        let (plugins, actions, surfaces) = overview_counters(snapshot);
        column = column.child(
            div()
                .w_full()
                .flex()
                .gap(px(8.0))
                .child(stat_card("插件", plugins, ui))
                .child(stat_card("动作", actions, ui))
                .child(stat_card("Surface", surfaces, ui)),
        );

        // 最近使用
        let mut recent = div().flex().flex_col().gap(px(2.0)).w_full();
        recent = recent.child(Label::new("最近使用").text_color(col(ui.text_muted)));
        if snapshot.recent.is_empty() {
            recent = recent.child(Label::new("还没有使用记录").text_color(col(ui.text_muted)));
        } else {
            let now = flick_domain::now_secs();
            for entry in snapshot.recent.iter().take(8) {
                let action_id = entry.action_id.clone();
                recent = recent.child(
                    div()
                        .id(format!("flick-recent-{}", entry.action_id))
                        .h(px(HOME_ROW_HEIGHT))
                        .w_full()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(BUTTON_RADIUS))
                        .cursor_pointer()
                        .hover(|style| style.bg(col(ui.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                // 主页条目直接执行：走独立的 `InvokeHomeAction` 通道
                                // （不参与候选身份校验，因为主页条目没有查询代次）。
                                this.dispatch(
                                    UiEvent::InvokeHomeAction(action_id.clone()),
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                        .child(
                            Label::new(entry.plugin_id.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        )
                        .child(
                            Label::new(relative_time(entry.used_at_secs, now))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        column = column.child(home_card(ui).child(recent));

        // 磁盘条形图
        column = column.child(home_card(ui).child(self.render_home_chart(ui)));

        // 备份/恢复入口
        column = column.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    Button::new("flick-home-backup")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("备份")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.home.notice = Some("备份功能即将支持".to_string());
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("flick-home-restore")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("恢复")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.home.notice = Some("恢复功能即将支持".to_string());
                            cx.notify();
                        })),
                ),
        );

        if let Some(notice) = &self.state.home.notice {
            column = column.child(
                Label::new(notice.clone())
                    .text_size(px(12.0))
                    .text_color(col(ui.text_muted)),
            );
        }

        column.into_any_element()
    }

    /// 磁盘占用横向条形图：每行一个插件，内部分段按四类占用堆叠。
    fn render_home_chart(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        let max_total = snapshot
            .plugins
            .iter()
            .map(|plugin| plugin.size.total())
            .max()
            .unwrap_or(0);
        let mut chart = div()
            .id("flick-home-chart")
            .w_full()
            .h(px(HOME_CHART_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0));
        if max_total == 0 {
            chart = chart.child(Label::new("暂无占用数据").text_color(col(ui.text_muted)));
            return chart.into_any_element();
        }
        for plugin in &snapshot.plugins {
            let mut bar = div()
                .flex()
                .h(px(14.0))
                .w_full()
                .rounded(px(4.0))
                .overflow_hidden();
            for (index, ratio) in bar_segments(&plugin.size, max_total) {
                let color = match index {
                    0 => ui.chart_data,
                    1 => ui.chart_cache,
                    2 => ui.chart_tmp,
                    _ => ui.chart_body,
                };
                bar = bar.child(
                    div()
                        .h_full()
                        // `relative(f32)` 来自 gpui 的 geometry 模块（`use gpui_kit::*;` 已带入）。
                        .flex_basis(relative(ratio))
                        .bg(col(color)),
                );
            }
            chart = chart.child(
                div()
                    .h(px(HOME_BAR_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .child(Label::new(plugin.name.clone()).text_size(px(12.0))),
                    )
                    .child(div().flex_1().child(bar))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(format_size(plugin.size.total()))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    ),
            );
        }
        // 图例
        chart = chart.child(
            div()
                .flex()
                .gap(px(10.0))
                .pt(px(6.0))
                .child(legend(ui.chart_data, "数据", ui))
                .child(legend(ui.chart_cache, "缓存", ui))
                .child(legend(ui.chart_tmp, "临时", ui))
                .child(legend(ui.chart_body, "本体", ui)),
        );
        chart.into_any_element()
    }

    /// 我的插件（只读）。
    ///
    /// 顶部先渲染注册失败区：注册失败与依赖失败的插件只在这里出现，
    /// 不进入下面的正常插件列表（也不进概览页的条形图）。
    fn render_home_plugins(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        if snapshot.plugins.is_empty() && snapshot.plugin_failures.is_empty() {
            return Label::new("还没有安装任何插件")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        if !snapshot.plugin_failures.is_empty() {
            column = column.child(
                Label::new(format!("注册失败（{}）", snapshot.plugin_failures.len()))
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted)),
            );
            for failure in &snapshot.plugin_failures {
                column = column.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .w_full()
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(Label::new(failure.name.clone()).text_color(col(ui.text)))
                                .child(
                                    Label::new(failure.plugin_id.clone())
                                        .text_size(px(11.0))
                                        .text_color(col(ui.text_muted)),
                                ),
                        )
                        .child(
                            Label::new(failure.summary.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        for plugin in &snapshot.plugins {
            column = column.child(
                div()
                    .h(px(HOME_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(plugin.name.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(format!("v{}", plugin.version))
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(plugin.author.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(format!(
                            "{} 动作 · {} Surface · {}",
                            plugin.action_count,
                            plugin.surface_count,
                            format_size(plugin.size.total())
                        ))
                        .text_size(px(11.0))
                        .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    /// 快捷方式（只读）。
    fn render_home_shortcuts(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        if snapshot.shortcuts.is_empty() {
            return Label::new("还没有绑定快捷键")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for binding in &snapshot.shortcuts {
            column = column.child(
                div()
                    .h(px(HOME_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(binding.shortcut.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(binding.label.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    /// 所有功能（只读）。
    fn render_home_actions(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        if snapshot.actions.is_empty() {
            return Label::new("还没有注册任何动作")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for entry in &snapshot.actions {
            column = column.child(
                div()
                    .h(px(HOME_ACTION_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(entry.plugin_id.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    /// 渲染一个小节的 tag（标题）行。
    fn render_section_header(&self, title: &str, ui: &theme::UiTheme) -> AnyElement {
        div()
            .w_full()
            .h(px(crate::search_layout::SECTION_HEADER_HEIGHT))
            .flex()
            .items_center()
            .child(
                Label::new(title.to_string())
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted)),
            )
            .into_any_element()
    }

    /// 从结果图标声明解析出可渲染来源；没有图标时返回 `None`。
    ///
    /// SVG 返回内联字节（由 `gpui::img` 走 SVG 渲染器并保留颜色），
    /// PNG/JPEG 等位图返回文件路径，交给 gpui 图片缓存；两者都不经过
    /// 会按文字色重绘的 `Icon::data`。
    fn result_icon(&self, item: &flick_domain::SearchResult) -> Option<ResultIcon> {
        match item.icon.as_ref()? {
            flick_domain::IconRef::Svg(text) => {
                crate::app::plugin_icon_bytes(text).map(ResultIcon::Svg)
            }
            flick_domain::IconRef::Path(text) => {
                // 先按路径判断位图：位图不能读成字符串，也不能交给 SVG 渲染。
                if let Some(path) = resolve_icon_file_path(text)
                    && is_raster_image_path(&path)
                {
                    return Some(ResultIcon::Raster(path));
                }
                crate::app::plugin_icon_bytes(text).map(ResultIcon::Svg)
            }
        }
    }

    /// 渲染搜索结果图标：SVG/位图都走 `gpui::img`，无图标回退首字符。
    ///
    /// 不能把应用图标交给 `Icon::data`：它会按 `text_color` 重新着色，
    /// 彩色 SVG 会被压成灰白单色；`gpui::img` 直接按图片原色渲染。
    fn render_result_icon(
        &self,
        item: &flick_domain::SearchResult,
        icon_size: f32,
        ui: &theme::UiTheme,
    ) -> AnyElement {
        match self.result_icon(item) {
            Some(ResultIcon::Svg(bytes)) => render_svg_image(&bytes, icon_size),
            Some(ResultIcon::Raster(path)) => render_raster_image(&path, icon_size),
            None => div()
                .w(px(icon_size))
                .h(px(icon_size))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Label::new(
                        item.title
                            .chars()
                            .next()
                            .map(String::from)
                            .unwrap_or_default(),
                    )
                    .text_size(px(16.0))
                    .text_color(col(ui.text_muted)),
                )
                .into_any_element(),
        }
    }

    /// 渲染聚合模式（Grid）：方块按面板宽度均分，图标在上、名称在下。
    fn render_result_grid(
        &self,
        section: &crate::search_layout::ResultSection,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor = section.positions.first().copied().unwrap_or(0);
        let columns = crate::search_layout::tile_columns(&self.metrics);
        let column_gap = crate::search_layout::grid_column_gap(&self.metrics, columns);
        let tile_size = crate::search_layout::grid_tile_size(&self.metrics, columns);
        let entries: Vec<_> = section
            .items
            .iter()
            .zip(section.positions.iter().copied())
            .collect();
        // 面板本身已有 `padding_h` 左右内边距，这里不能再加，否则最后一列会超界。
        let mut grid = div()
            .id(format!("flick-result-grid-{anchor}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(self.metrics.row_gap));
        // 显式按列数切行：flex_wrap 会按宽度“能塞几个塞几个”，无法保证真正按列数排。
        // 行不强制 w_full，避免 GPUI 在尾部再计入一次 gap 而把最后一个方块顶出右边缘。
        for row_entries in entries.chunks(columns.max(1)) {
            let mut row = div().flex().gap(px(column_gap));
            for &(item, position) in row_entries {
                row = row.child(self.render_result_tile(item, position, tile_size, ui, cx));
            }
            grid = grid.child(row);
        }
        grid.into_any_element()
    }

    /// 渲染单个网格方块；`size` 为按面板宽度反算出的边长，保持宽高一致。
    fn render_result_tile(
        &self,
        item: &flick_domain::SearchResult,
        index: usize,
        size: f32,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.state.panel.selection.index;
        let (bg, fg) = if selected {
            (ui.selected_bg, ui.selected_fg)
        } else {
            (ui.surface, ui.text)
        };
        let icon = self.render_result_icon(item, tile_icon_size(size), ui);
        let (first_line, second_line) = split_tile_title(&item.title, size);
        let tile = div()
            .id(format!("flick-result-tile-{}", item.id))
            .w(px(size))
            .h(px(size))
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_start()
            .gap(px(TILE_LAYER_GAP))
            .pt(px(TILE_INNER_PADDING))
            .pb(px(TILE_INNER_PADDING))
            .rounded(px(RESULT_TILE_RADIUS))
            .bg(col(bg))
            .text_color(col(fg))
            .cursor_pointer()
            .hover(|style| style.bg(col(ui.hover_bg)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.state.panel.selection.index != index {
                    this.state.panel.selection.index =
                        index.clamp(0, this.state.panel.selection.total.saturating_sub(1));
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.state.panel.selection.index = index;
                    this.dispatch(UiEvent::Submitted, window, cx);
                    cx.stop_propagation();
                }),
            );
        tile.child(icon)
            .child(render_tile_text_line(&first_line, ui))
            .child(render_tile_text_line(&second_line, ui))
            .into_any_element()
    }

    /// 渲染列表模式（List）：图标 + 标题/副标题双行，行高 56。
    fn render_result_list(
        &self,
        section: &crate::search_layout::ResultSection,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor = section.positions.first().copied().unwrap_or(0);
        let mut list = div()
            .id(format!("flick-result-list-{anchor}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(self.metrics.row_gap));
        for (item, position) in section.items.iter().zip(section.positions.iter().copied()) {
            list = list.child(self.render_result_list_row(item, position, ui, cx));
        }
        list.into_any_element()
    }

    /// 渲染列表模式的一条结果行。
    fn render_result_list_row(
        &self,
        item: &flick_domain::SearchResult,
        index: usize,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.state.panel.selection.index;
        let (bg, fg) = if selected {
            (ui.selected_bg, ui.selected_fg)
        } else {
            (ui.surface, ui.text)
        };
        let icon = self.render_result_icon(item, 20.0, ui);
        let mut row = div()
            .id(format!("flick-result-row-{}", item.id))
            .h(px(self.metrics.row_height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px_3()
            .rounded(px(self.metrics.radius_row))
            .bg(col(bg))
            .text_color(col(fg))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.state.panel.selection.index != index {
                    this.state.panel.selection.index =
                        index.clamp(0, this.state.panel.selection.total.saturating_sub(1));
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.state.panel.selection.index = index;
                    this.dispatch(UiEvent::Submitted, window, cx);
                    cx.stop_propagation();
                }),
            );

        row = row.child(
            div()
                .w(px(24.0))
                .h(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon),
        );

        // 标题：有 `matched_range` 时把命中片段单独染成高亮块。
        let mut title_row = div().flex().items_center();
        if let Some((before, matched, after)) = split_title_by_range(
            &item.title,
            item.highlight.as_ref().map(|h| (h.start, h.end)),
        ) {
            let chip_bg = if selected { ui.surface } else { ui.selected_bg };
            if !before.is_empty() {
                title_row = title_row.child(Label::new(before));
            }
            title_row = title_row.child(
                div()
                    .rounded(px(3.0))
                    .px(px(1.0))
                    .bg(col(chip_bg))
                    .text_color(col(ui.selected_fg))
                    .child(Label::new(matched)),
            );
            if !after.is_empty() {
                title_row = title_row.child(Label::new(after));
            }
        } else {
            title_row = title_row.child(Label::new(item.title.clone()).truncate());
        }
        let mut text_col = div()
            .flex()
            .flex_col()
            .min_w(px(0.0))
            .justify_center()
            .child(title_row);
        if let Some(subtitle) = &item.subtitle {
            text_col = text_col.child(
                Label::new(subtitle.clone())
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted))
                    .truncate(),
            );
        }
        row = row.child(text_col);
        if let Some(badge) = item.execution.as_ref().and_then(|e| e.badge.as_ref()) {
            row = row.child(
                div()
                    .rounded_full()
                    .px_2()
                    .bg(col(ui.selected_bg))
                    .text_color(col(ui.selected_fg))
                    .child(Label::new(badge.clone())),
            );
        }
        row.into_any_element()
    }

    /// 偏好设置：按命名空间分组，逐项渲染控件；改动即时提交。
    /// 渲染「最近使用」一行：按插件去重的方形入口；不可见时返回 `None`。
    ///
    /// 方块点击走 `UiToHost::InvokeAction`：它不要求查询代次与候选身份，
    /// 用插件 id 作为纯文本输入直接打开该插件的插件页。
    fn render_recent_row(&self, ui: &theme::UiTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !crate::app::recent_section_visible(&self.state) {
            return None;
        }
        let size = crate::search_layout::recent_tile_size(&self.metrics);
        let mut row = div()
            .id("flick-recent-row")
            .w_full()
            .h(px(size))
            .flex()
            .items_center()
            .gap(px(self.metrics.row_gap))
            .min_w(px(0.0))
            .overflow_x_scroll()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        for entry in &self.state.recent {
            let title = recent_tile_title(entry);
            let name = if entry.plugin_name.is_empty() {
                entry.plugin_id.clone()
            } else {
                entry.plugin_name.clone()
            };
            let action_id = entry.action_id.clone();
            let bytes = entry
                .plugin_icon
                .as_deref()
                .and_then(|key| self.state.icon_cache.get(key).cloned().flatten());
            let (first_line, second_line) = split_tile_title(&title, size);
            let icon_size = tile_icon_size(size);
            let icon = match bytes {
                Some(bytes) => render_svg_image(&bytes, icon_size),
                None => div()
                    .w(px(icon_size))
                    .h(px(icon_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Label::new(name.chars().next().map(String::from).unwrap_or_default())
                            .text_size(px(16.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .into_any_element(),
            };
            let tile = div()
                .id(format!("flick-recent-{}", entry.action_id.as_str()))
                .w(px(size))
                .h(px(size))
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .justify_start()
                .gap(px(TILE_LAYER_GAP))
                .pt(px(TILE_INNER_PADDING))
                .pb(px(TILE_INNER_PADDING))
                .rounded(px(RESULT_TILE_RADIUS))
                .bg(col(ui.surface))
                .cursor_pointer()
                .text_color(col(ui.text))
                .hover(|style| style.bg(col(ui.hover_bg)));
            row = row.child(
                tile.child(icon)
                    .child(render_tile_text_line(&first_line, ui))
                    .child(render_tile_text_line(&second_line, ui))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            // 点击方块直接执行对应的 Action。
                            let invocation_id = flick_domain::InvocationId::new();
                            this.state.panel.active_invocation = Some(invocation_id);
                            let _ = this.host_tx.send(UiToHost::InvokeAction {
                                invocation_id,
                                action_id: action_id.clone(),
                                input: flick_domain::ActionInput::none(),
                            });
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::search_layout::SECTION_GAP))
                .child(
                    div()
                        .w_full()
                        .h(px(crate::search_layout::SECTION_HEADER_HEIGHT))
                        .flex()
                        .items_center()
                        .child(
                            Label::new(crate::search_layout::RECENT_SECTION_TITLE)
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                )
                .child(row)
                .into_any_element(),
        )
    }

    fn render_home_preferences(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 先克隆出设置分组：下面要调 `&mut self` 的 `render_setting_row`，
        // 直接借用 `self.state.home.snapshot` 会和可变借用冲突。
        let entries = match &self.state.home.snapshot {
            Some(snapshot) => snapshot.settings.clone(),
            None => return div().into_any_element(),
        };
        if entries.is_empty() {
            return Label::new("没有可配置的设置项")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(12.0)).w_full();
        for entry in &entries {
            let mut group = div().flex().flex_col().gap(px(4.0)).w_full();
            group = group.child(
                Label::new(entry.label.clone())
                    .text_size(px(13.0))
                    .text_color(col(ui.text_muted)),
            );
            for declaration in &entry.declarations {
                group = group.child(self.render_setting_row(entry, declaration, window, ui, cx));
            }
            column = column.child(group);
        }
        column.into_any_element()
    }

    /// 单个设置项：左标题 + 右控件 + 重置按钮。
    fn render_setting_row(
        &mut self,
        entry: &flick_domain::SettingsPageEntry,
        declaration: &flick_domain::SettingDecl,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use flick_domain::{SettingKind, SettingValue};

        let key = flick_domain::SettingKey::new(entry.namespace.clone(), declaration.key.clone());
        let current = entry.values.get(&declaration.key).cloned();

        let control: AnyElement = if declaration.secret {
            // secret 永不回显：只显示是否已设置。
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Label::new(secret_hint(
                        entry.configured.iter().any(|key| key == &declaration.key),
                    ))
                    .text_size(px(12.0))
                    .text_color(col(ui.text_muted)),
                )
                .into_any_element()
        } else {
            match &declaration.kind {
                SettingKind::Bool => {
                    let checked = matches!(current, Some(SettingValue::Bool(true)));
                    let key_for_click = key.clone();
                    // `ElementId` 只对 `(&'static str, usize/u64/u32/EntityId)` 有
                    // `From` 实现，`(&'static str, &str)` 没有；设置项的 key 是
                    // 运行时字符串，因此用 `String` 走 `From<String>`。
                    Switch::new(format!("flick-setting-switch-{}", declaration.key))
                        .checked(checked)
                        // `Switch` 的回调签名是 `Fn(&bool, &mut Window, &mut App)`，
                        // 自带 window，直接交给 `cx.listener` 即可。
                        .on_click(cx.listener(move |this, value: &bool, _window, _cx| {
                            // 设置写入是「发消息给宿主」，不是本地 UI 事件，
                            // 因此直接走 `host_tx`，不进 `UiEvent::Host`（后者承载 HostToUi）。
                            let _ = this.host_tx.send(UiToHost::SetSetting {
                                key: key_for_click.clone(),
                                value: SettingValue::Bool(*value),
                            });
                        }))
                        .into_any_element()
                }
                SettingKind::Enum { variants } => {
                    let selected =
                        enum_index(variants, current.as_ref().and_then(SettingValue::as_str));
                    let variants = variants.clone();
                    let trigger_label = variants
                        .get(selected)
                        .map(|variant| setting_variant_label(variant))
                        .unwrap_or("—")
                        .to_string();
                    let weak_self = cx.entity().downgrade();
                    let key_for_menu = key.clone();
                    Button::new(format!(
                        "flick-setting-dropdown-{}",
                        declaration.key
                    ))
                    .small()
                    .outline()
                    .rounded(px(BUTTON_RADIUS))
                    .label(trigger_label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for (index, variant) in variants.iter().enumerate() {
                            let variant = variant.clone();
                            let weak_self = weak_self.clone();
                            let key = key_for_menu.clone();
                            menu = menu.item(
                                PopupMenuItem::new(setting_variant_label(&variant))
                                    .checked(index == selected)
                                    .on_click(move |_, _, app| {
                                        if let Some(this) = weak_self.upgrade() {
                                            let _ = this.update(app, |this, _| {
                                                let _ = this.host_tx.send(
                                                    UiToHost::SetSetting {
                                                        key: key.clone(),
                                                        value: SettingValue::Enum(
                                                            variant.clone(),
                                                        ),
                                                    },
                                                );
                                            });
                                        }
                                    }),
                            );
                        }
                        menu
                    })
                    .into_any_element()
                }
                SettingKind::Integer {
                    min,
                    max,
                    step: Some(step),
                } => {
                    let value = match current {
                        Some(SettingValue::Integer(number)) => number,
                        _ => *min,
                    };
                    let unit = declaration
                        .unit
                        .as_ref()
                        .map(|unit| format!(" {unit}"))
                        .unwrap_or_default();
                    let dec = stepped_value(value, *step, *min, *max, -1);
                    let inc = stepped_value(value, *step, *min, *max, 1);
                    let key_dec = key.clone();
                    let key_inc = key.clone();
                    let mut dec_button = div()
                        .id(format!("flick-setting-dec-{}", declaration.key))
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .child(Label::new("−").text_size(px(12.0)).text_color(col(ui.text)));
                    dec_button = match dec {
                        Some(next) => dec_button
                            .cursor_pointer()
                            .hover(|style| style.bg(col(ui.hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    let _ = this.host_tx.send(UiToHost::SetSetting {
                                        key: key_dec.clone(),
                                        value: SettingValue::Integer(next),
                                    });
                                    cx.stop_propagation();
                                }),
                            ),
                        None => dec_button.opacity(0.4),
                    };
                    let mut inc_button = div()
                        .id(format!("flick-setting-inc-{}", declaration.key))
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .child(Label::new("+").text_size(px(12.0)).text_color(col(ui.text)));
                    inc_button = match inc {
                        Some(next) => inc_button
                            .cursor_pointer()
                            .hover(|style| style.bg(col(ui.hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    let _ = this.host_tx.send(UiToHost::SetSetting {
                                        key: key_inc.clone(),
                                        value: SettingValue::Integer(next),
                                    });
                                    cx.stop_propagation();
                                }),
                            ),
                        None => inc_button.opacity(0.4),
                    };
                    div()
                        .w(px(160.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(dec_button)
                        .child(
                            Label::new(format!("{value}{unit}"))
                                .text_size(px(12.0))
                                .text_color(col(ui.text)),
                        )
                        .child(inc_button)
                        .into_any_element()
                }
                SettingKind::Integer { .. } | SettingKind::String | SettingKind::Path => {
                    // `step: None` 的整数走这里，与既有实现一致：200px 单行输入框。
                    let initial = current
                        .as_ref()
                        .and_then(|value| match value {
                            SettingValue::Integer(number) => Some(number.to_string()),
                            other => other.as_str().map(str::to_string),
                        })
                        .unwrap_or_default();
                    let input = self.setting_input(&key, &declaration.kind, &initial, window, cx);
                    div()
                        .w(px(200.0))
                        .flex_none()
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .with_size(gpui_kit::component::Size::Small),
                        )
                        .into_any_element()
                }
                SettingKind::Accelerator => {
                    let display = match current {
                        Some(SettingValue::Accelerator(value)) if !value.is_empty() => value,
                        _ => "未配置".to_string(),
                    };
                    let capturing = self
                        .capturing_accelerator
                        .as_ref()
                        .is_some_and(|active| active.key == declaration.key);
                    let text = if capturing {
                        "按下组合键…".to_string()
                    } else {
                        display
                    };
                    let key_for_capture = key.clone();
                    div()
                        .id(format!("flick-setting-accelerator-{}", declaration.key))
                        .w(px(160.0))
                        .h(px(24.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .cursor_pointer()
                        .bg(col(ui.surface))
                        .text_color(col(if capturing { ui.selected_fg } else { ui.text }))
                        .hover(|style| style.bg(col(ui.hover_bg)))
                        .child(Label::new(text).text_size(px(12.0)).truncate())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.capturing_accelerator = Some(key_for_capture.clone());
                                // 先让宿主释放全局键，否则按已注册的组合键会被 Portal 抢走。
                                let _ = this
                                    .host_tx
                                    .send(UiToHost::SuspendShortcuts { suspended: true });
                                // 捕获期间把焦点留在面板上，确保按键仍走 capture 链。
                                window.focus(&this.focus, cx);
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .into_any_element()
                }
                SettingKind::Json => {
                    let initial = current
                        .as_ref()
                        .and_then(|value| match value {
                            SettingValue::Json(json) => serde_json::to_string(json).ok(),
                            other => other.as_str().map(str::to_string),
                        })
                        .unwrap_or_default();
                    let input = self.setting_input(&key, &declaration.kind, &initial, window, cx);
                    div()
                        .w(px(200.0))
                        .flex_none()
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .with_size(gpui_kit::component::Size::Small),
                        )
                        .into_any_element()
                }
            }
        };

        let key_for_reset = key;
        div()
            .h(px(HOME_SETTING_ROW_HEIGHT))
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                // `min_w(0)` + `truncate`：说明文字再长也只截断显示，
                // 不会把右侧控件推出面板。
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(
                        Label::new(declaration.label.clone())
                            .truncate()
                            .text_color(col(ui.text)),
                    )
                    .child(
                        Label::new(declaration.description.clone())
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            )
            .child(div().flex_none().child(control))
            .child(
                div()
                    .id(format!("flick-setting-reset-{}", declaration.key))
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(BUTTON_RADIUS))
                    .cursor_pointer()
                    .hover(|style| style.bg(col(ui.hover_bg)))
                    .child(
                        Icon::new(IconName::Undo)
                            .with_size(gpui_kit::component::Size::XSmall)
                            .text_color(col(ui.text_muted)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            let _ = this.host_tx.send(UiToHost::ResetSetting {
                                key: key_for_reset.clone(),
                            });
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element()
    }

    /// 取（或惰性创建）某个设置项的文本输入控件。
    ///
    /// `Input` 没有 `on_change` 构建器（gpui-component 0.11），改动事件走
    /// `cx.subscribe_in` 订阅 `InputEvent::Change`，与主搜索框同一套做法；
    /// `set_value` 内部会关闭事件发射，因此回填初值不会触发提交。
    fn setting_input(
        &mut self,
        key: &flick_domain::SettingKey,
        kind: &flick_domain::SettingKind,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let cache_key = key.qualified();
        if let Some(input) = self.home_inputs.get(&cache_key).cloned() {
            // 快照刷新（重置、外部改动）后同步回控件；正在编辑时不打断用户输入。
            let w = &mut *window;
            input.update(cx, |state, cx| {
                if !state.focus_handle(cx).is_focused(w) && state.value().to_string() != initial {
                    state.set_value(initial.to_string(), w, cx);
                }
            });
            return input;
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial.to_string(), window, cx);
            state
        });
        let key_for_change = key.clone();
        let kind = kind.clone();
        let sub = cx.subscribe_in(&input, window, move |this, state, event, _window, cx| {
            if let InputEvent::Change = event {
                let text = state.read(cx).value().to_string();
                // 类型不符或越界时只丢弃本次改动，界面上保留用户输入。
                if let Some(value) = setting_value_from_text(&kind, &text) {
                    let _ = this.host_tx.send(UiToHost::SetSetting {
                        key: key_for_change.clone(),
                        value,
                    });
                }
            }
        });
        self._widget_subs.push(sub);
        self.home_inputs.insert(cache_key, input.clone());
        input
    }

    /// 关于（只读）。
    fn render_home_about(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.home.snapshot else {
            return div().into_any_element();
        };
        let (plugins, actions, _) = overview_counters(snapshot);
        let rows = [
            ("应用", flick_domain::APP_ID.to_string()),
            ("版本", env!("CARGO_PKG_VERSION").to_string()),
            (
                "构建",
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
                .to_string(),
            ),
            ("插件数", plugins.to_string()),
            ("动作数", actions.to_string()),
        ];
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for (label, value) in rows {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(label)
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(value)
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        for (name, path) in &snapshot.paths {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(name.clone())
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(path.clone())
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        column.into_any_element()
    }
}

/// 把设置项的输入文本转成领域值；类型不符或越界时返回 `None`。
///
/// `Bool`/`Enum` 不走文本输入，因此这里只处理其余四种。
pub(crate) fn setting_value_from_text(
    kind: &flick_domain::SettingKind,
    text: &str,
) -> Option<flick_domain::SettingValue> {
    use flick_domain::{SettingKind, SettingValue};
    match kind {
        SettingKind::Integer { min, max, step } => {
            let number = text.trim().parse::<i64>().ok()?;
            if !(*min..=*max).contains(&number) {
                return None;
            }
            if let Some(step) = step {
                if *step <= 0 || (number - min) % step != 0 {
                    return None;
                }
            }
            Some(SettingValue::Integer(number))
        }
        SettingKind::String => Some(SettingValue::String(text.to_string())),
        SettingKind::Path => Some(SettingValue::Path(text.to_string())),
        SettingKind::Json => parse_json_value(text).map(SettingValue::Json),
        SettingKind::Accelerator => {
            // 主要入口是捕获框；这里兼容手工输入，规则与 `SettingKind::validate` 一致。
            let normalized = flick_domain::normalize_shortcut(text).ok()?;
            if normalized.split('+').count() < 2 {
                return None;
            }
            Some(SettingValue::Accelerator(normalized))
        }
        SettingKind::Bool | SettingKind::Enum { .. } => None,
    }
}

/// 主页通用卡片容器：统一 13px 圆角、卡片底色与边框。
fn home_card(ui: &theme::UiTheme) -> Div {
    div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .p(px(12.0))
}

/// 概览页统计卡片。
fn stat_card(label: &'static str, value: usize, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex_1()
        .h(px(64.0))
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(
            Label::new(value.to_string())
                .text_size(px(18.0))
                .text_color(col(ui.text)),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 条形图图例项。
fn legend(color: (u8, u8, u8, u8), label: &'static str, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .rounded(px(2.0))
                .bg(col(color)),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 渲染文件/图片附件 chip；没有附件时返回 `None`（完全不占高度）。
/// 按步进求下一个值；越界返回 `None`（按钮置灰、不响应点击）。
pub(crate) fn stepped_value(
    current: i64,
    step: i64,
    min: i64,
    max: i64,
    delta: i64,
) -> Option<i64> {
    let next = current.saturating_add(step.saturating_mul(delta));
    (min..=max).contains(&next).then_some(next)
}

/// 把 gpui 的一次按键归一化成快捷键字符串；缺修饰键或归一化失败返回 `None`。
///
/// `Keystroke` 自带的 `Display` 是 `ctrl-alt-space` 这种小写连字符格式，
/// 不能直接喂给 `normalize_shortcut`——必须自己拼 `Ctrl+Alt+Space`。
pub(crate) fn accelerator_from_keystroke(keystroke: &gpui::Keystroke) -> Option<String> {
    let modifiers = &keystroke.modifiers;
    // `Fn` 不在 `normalize_shortcut` 的修饰键表里，直接拒绝。
    if modifiers.function {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push("Super");
    }
    // 至少一个修饰键，否则单键会抢走全局输入。
    if parts.is_empty() {
        return None;
    }
    parts.push(keystroke.key.as_str());
    flick_domain::normalize_shortcut(&parts.join("+")).ok()
}

fn render_attachment_chips(
    attachments: &Attachments,
    ui: &theme::UiTheme,
    metrics: &Metrics,
) -> Option<AnyElement> {
    if attachments.is_empty() {
        return None;
    }
    let row_height = if attachments.image.is_some() {
        crate::app::ATTACHMENT_IMAGE_HEIGHT
    } else {
        crate::app::ATTACHMENT_ROW_HEIGHT
    };
    let mut row = div()
        .w_full()
        .h(px(row_height))
        .flex()
        .items_center()
        .gap(px(CHIP_GAP))
        .px(px(metrics.input_padding_h))
        .overflow_hidden();

    // 先估算图片占用的宽度，文件 chip 在剩余宽度里尽量逐个展示；放不下的
    // 文件用末尾的 `+N` 角标表示，避免一行被撑爆或直接裁切无提示。
    let mut available = metrics.width - metrics.padding_h * 2.0 - metrics.input_padding_h * 2.0;
    if attachments.image.is_some() {
        available -= ATTACHMENT_IMAGE_WIDTH + CHIP_GAP;
    }
    let visible = visible_file_count(&attachments.files, available);
    for file in attachments.files.iter().take(visible) {
        row = row.child(render_file_chip(file, ui));
    }
    let hidden = attachments.files.len().saturating_sub(visible);
    if hidden > 0 {
        row = row.child(render_overflow_chip(hidden, ui));
    }
    if let Some(image) = &attachments.image {
        row = row.child(render_image_preview(image, ui));
    }
    Some(row.into_any_element())
}

/// 搜索结果 / 最近使用方块圆角，与搜索框保持一致。
const RESULT_TILE_RADIUS: f32 = 13.0;
/// 方块内容与左右/上下边框的统一内边距。
const TILE_INNER_PADDING: f32 = 6.0;
/// 方块内图标 / 文字两层之间的间距，与四周内边距保持一致。
const TILE_LAYER_GAP: f32 = 2.0;
/// 方块内每层文字固定占用的高度。
const TILE_TEXT_LINE_HEIGHT: f32 = 14.0;

/// 方块图标边长：把固定内边距、层间距和两行文字之外的剩余高度全部给图标，
/// 使图标、两行文字与上下边框的间距都严格等于 [`TILE_INNER_PADDING`]。
fn tile_icon_size(tile_size: f32) -> f32 {
    (tile_size - 2.0 * TILE_INNER_PADDING - 2.0 * TILE_LAYER_GAP - 2.0 * TILE_TEXT_LINE_HEIGHT)
        .max(16.0)
}

/// 渲染内联 SVG 字节；`Image::from_bytes` 会走 gpui 的 SVG 渲染器并保留颜色。
fn render_svg_image(bytes: &[u8], size: f32) -> AnyElement {
    let source = Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
    gpui_kit::img(source)
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// 渲染磁盘位图文件，交给 gpui 图片缓存按路径加载。
fn render_raster_image(path: &Path, size: f32) -> AnyElement {
    gpui_kit::img(path.to_path_buf())
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// 搜索结果图标的可渲染来源。
enum ResultIcon {
    /// 内联或文件里的 SVG 文本；用 `gpui::img` 渲染以保留图标自身颜色。
    Svg(Arc<[u8]>),
    /// PNG/JPEG 等位图文件，交给 `gpui::img` 走图片缓存。
    Raster(PathBuf),
}

/// 把图标声明里的路径解析为本地文件；支持绝对路径、当前目录和可执行文件同目录。
fn resolve_icon_file_path(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('<') {
        return None;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(path)))
        .filter(|candidate| candidate.is_file())
}

/// 是否是可交给图片渲染器的位图扩展名（SVG 走单独的文本路径）。
fn is_raster_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "ico"
            )
        })
}

/// 把方块标题拆成两层：整体放得下就只占第一层；放不下时按第一个空白切分。
///
/// 应用名常见「Visual Studio Code」这类多词名称，用户要求过长时按第一个空格
/// 拆成两行；动作/插件标题走同一规则。无穷小/无空格的长标题交给 Label 截断。
fn split_tile_title(title: &str, tile_size: f32) -> (String, String) {
    let title = title.trim();
    let available = (tile_size - 12.0).max(0.0);
    if title.is_empty() || estimated_label_width(title) <= available {
        return (title.to_string(), String::new());
    }
    if let Some((index, _)) = title.char_indices().find(|(_, ch)| ch.is_whitespace()) {
        let first = title[..index].trim();
        let second = title[index..].trim();
        if !first.is_empty() && !second.is_empty() {
            return (first.to_string(), second.to_string());
        }
    }
    (title.to_string(), String::new())
}

/// 渲染方块里的一层文字（固定高度，保证图标 + 两行文字的三层结构稳定）。
fn render_tile_text_line(text: &str, ui: &theme::UiTheme) -> AnyElement {
    div()
        .w_full()
        .h(px(TILE_TEXT_LINE_HEIGHT))
        .px(px(TILE_INNER_PADDING))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Label::new(text.to_string())
                .text_size(px(11.0))
                .text_color(col(ui.text_muted))
                .truncate(),
        )
        .into_any_element()
}

/// 文件 chip 之间的间距。
const CHIP_GAP: f32 = 6.0;
/// 图片预览宽度上限（逻辑像素）。
const ATTACHMENT_IMAGE_WIDTH: f32 = 96.0;
/// chip 除文字外的固定开销（图标 + 左右内边距 + 内部间距）。
const CHIP_BASE_WIDTH: f32 = 38.0;
/// `+N` 角标的估算宽度。
const OVERFLOW_BADGE_WIDTH: f32 = 34.0;

/// 估算文本在 chip 里占用的宽度：ASCII 约 7px，CJK/全角约 14px。
/// 设置页枚举值的展示文案：底层仍保留 `gpui` 兼容旧配置，界面显示 `default`。
fn setting_variant_label(variant: &str) -> &str {
    match variant {
        "gpui" => "default",
        other => other,
    }
}

fn estimated_label_width(label: &str) -> f32 {
    label
        .chars()
        .map(|ch| if ch.is_ascii() { 7.0 } else { 14.0 })
        .sum()
}

/// 计算一行能完整展示多少个文件 chip；至少展示第一个。
fn visible_file_count(files: &[FileInput], available_width: f32) -> usize {
    if files.is_empty() {
        return 0;
    }
    let mut used = 0.0;
    let mut count = 0;
    for (index, file) in files.iter().enumerate() {
        let width =
            CHIP_BASE_WIDTH + estimated_label_width(&crate::input_capture::display_label(file));
        let gap = if count == 0 { 0.0 } else { CHIP_GAP };
        // 后面还有文件时预留一个 `+N` 角标的位置。
        let reserve = if index + 1 < files.len() {
            OVERFLOW_BADGE_WIDTH + CHIP_GAP
        } else {
            0.0
        };
        if count > 0 && used + gap + width + reserve > available_width {
            break;
        }
        used += gap + width;
        count += 1;
    }
    count.max(1)
}

/// 单个文件/文件夹 chip：图标 + 截断文件名（扩展名保留）。
fn render_file_chip(file: &FileInput, ui: &theme::UiTheme) -> AnyElement {
    let icon = if file.is_dir {
        IconName::Folder
    } else {
        IconName::FileText
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .rounded_full()
        .px_2()
        .py(px(2.0))
        .bg(col(ui.surface))
        .text_color(col(ui.text))
        .child(Icon::new(icon).small().text_color(col(ui.text_muted)))
        .child(Label::new(crate::input_capture::display_label(file)))
        .into_any_element()
}

/// 超出一行时显示的 `+N` 角标。
fn render_overflow_chip(hidden: usize, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .px_2()
        .py(px(2.0))
        .bg(col(ui.surface))
        .text_color(col(ui.text_muted))
        .text_size(px(12.0))
        .child(format!("+{hidden}"))
        .into_any_element()
}

/// 剪贴板图片预览：最大 96×64 逻辑像素，等比缩放（gpui 默认 ObjectFit::Contain）。
fn render_image_preview(image: &ImageData, ui: &theme::UiTheme) -> AnyElement {
    let format = ImageFormat::from_mime_type(&image.mime).unwrap_or(ImageFormat::Png);
    let source = Arc::new(Image::from_bytes(format, image.bytes.clone()));
    div()
        .w(px(96.0))
        .h(px(64.0))
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(col(ui.surface))
        .child(gpui_kit::img(source).w_full().h_full())
        .into_any_element()
}

/// 按 `matched_range`（字符区间）把标题拆成「命中前 / 命中 / 命中后」三段，
/// 供结果行高亮匹配片段。区间非法（空区间、越界、`None`）时返回 `None`，
/// 调用方退回整串渲染。
fn split_title_by_range(
    title: &str,
    range: Option<(usize, usize)>,
) -> Option<(String, String, String)> {
    let (start, end) = range?;
    let chars: Vec<char> = title.chars().collect();
    if start >= end || end > chars.len() {
        return None;
    }
    let before: String = chars[..start].iter().collect();
    let matched: String = chars[start..end].iter().collect();
    let after: String = chars[end..].iter().collect();
    Some((before, matched, after))
}

/// Surface 内一个可编辑文本节点的值快照（用于建立/同步控件）。
pub(crate) struct InputSpec {
    pub id: String,
    pub value: String,
    pub placeholder: Option<String>,
}

/// 递归收集 Surface 节点中的 Input/TextArea（含 Section/Row/Column 子节点）。
pub(crate) fn collect_inputs(nodes: &[SurfaceNode], out: &mut Vec<InputSpec>) {
    for node in nodes {
        match node {
            SurfaceNode::Input {
                id,
                value,
                placeholder,
            } => out.push(InputSpec {
                id: id.clone(),
                value: value.clone(),
                placeholder: placeholder.clone(),
            }),
            SurfaceNode::TextArea {
                id,
                value,
                placeholder,
                ..
            } => out.push(InputSpec {
                id: id.clone(),
                value: value.clone(),
                placeholder: placeholder.clone(),
            }),
            SurfaceNode::Section { children, .. }
            | SurfaceNode::Row { children, .. }
            | SurfaceNode::Column { children, .. } => collect_inputs(children, out),
            _ => {}
        }
    }
}

/// 最近使用方块的标题：直接用 Action 标题，不再用插件名。
fn recent_tile_title(entry: &flick_domain::RecentEntry) -> String {
    entry.title.clone()
}

/// 是否应显示「正在执行」占位行；有活动调用时隐藏结果列表。
fn should_show_running_row(active: Option<flick_domain::InvocationId>) -> bool {
    active.is_some()
}

/// 面板搜索框当前期望的灰色占位文字：优先取已打开 Surface 的声明。
fn desired_placeholder(open: Option<&SurfaceOpen>) -> String {
    open.and_then(|o| o.search_placeholder.clone())
        .unwrap_or_else(|| "搜索".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        accelerator_from_keystroke, desired_placeholder, estimated_label_width,
        is_raster_image_path, recent_tile_title, setting_value_from_text,
        setting_variant_label, should_show_running_row, split_tile_title,
        split_title_by_range, stepped_value, tile_icon_size, visible_file_count,
        RESULT_TILE_RADIUS,
    };
    use flick_domain::{FileInput, SettingKind, SettingValue, SurfaceOpen};
    use std::path::Path;
    // `gpui_kit` 把 gpui 自身重导出为 `gpui`，测试模块里要单独引入。
    use gpui_kit::gpui;

    #[test]
    fn desired_placeholder_uses_opened_surface_or_default() {
        assert_eq!(desired_placeholder(None::<&SurfaceOpen>), "搜索");
        let open = SurfaceOpen {
            surface_id: "s".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            content: flick_domain::SurfaceContent {
                schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
                title: None,
                body: Vec::new(),
            },
            needs_search: true,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: Some("找文件…".into()),
        };
        assert_eq!(desired_placeholder(Some(&open)), "找文件…");
    }

    /// 整数设置项只在范围内才提交，越界与非法文本都丢弃。
    #[test]
    fn integer_setting_rejects_out_of_range_and_garbage() {
        let kind = SettingKind::Integer {
            min: 1,
            max: 20,
            step: None,
        };
        assert_eq!(
            setting_value_from_text(&kind, "5"),
            Some(SettingValue::Integer(5))
        );
        assert_eq!(setting_value_from_text(&kind, "21"), None);
        assert_eq!(setting_value_from_text(&kind, "abc"), None);
    }

    /// 步进控件在边界处停下，0 仍是合法值（「关闭」语义）。
    #[test]
    fn stepped_value_stops_at_bounds() {
        assert_eq!(stepped_value(20, 5, 5, 30, 1), Some(25));
        assert_eq!(stepped_value(20, 5, 5, 30, -1), Some(15));
        assert_eq!(stepped_value(30, 5, 5, 30, 1), None);
        assert_eq!(stepped_value(5, 5, 5, 30, -1), None);
        // 0 是合法的「关闭」值，不能被当成下界排除。
        assert_eq!(stepped_value(2, 2, 0, 30, -1), Some(0));
    }

    /// 快捷键捕获必须带修饰键，且归一化成 `Alt+Space` 这类规范形式。
    #[test]
    fn accelerator_requires_modifier_key() {
        let plain = gpui::Keystroke {
            modifiers: gpui::Modifiers::default(),
            key: "a".to_string(),
            key_char: None,
        };
        assert_eq!(accelerator_from_keystroke(&plain), None);

        let with_alt = gpui::Keystroke {
            modifiers: gpui::Modifiers {
                alt: true,
                ..gpui::Modifiers::default()
            },
            key: "space".to_string(),
            key_char: None,
        };
        assert_eq!(
            accelerator_from_keystroke(&with_alt),
            Some("Alt+Space".to_string())
        );
    }

    /// 手工输入的快捷键文本同样要求修饰键。
    #[test]
    fn accelerator_text_requires_modifier() {
        let kind = SettingKind::Accelerator;
        assert_eq!(
            setting_value_from_text(&kind, "alt+space"),
            Some(SettingValue::Accelerator("Alt+Space".to_string()))
        );
        assert_eq!(setting_value_from_text(&kind, "space"), None);
    }

    /// Json 设置项要求能解析，纯文本不提交。
    #[test]
    fn json_setting_requires_parseable_text() {
        let kind = SettingKind::Json;
        assert!(matches!(
            setting_value_from_text(&kind, "{\"a\":1}"),
            Some(SettingValue::Json(_))
        ));
        assert_eq!(setting_value_from_text(&kind, "oops"), None);
    }

    /// Bool / Enum 由专用控件处理，文本通道一律返回 None。
    #[test]
    fn text_channel_ignores_bool_and_enum() {
        assert_eq!(setting_value_from_text(&SettingKind::Bool, "true"), None);
        assert_eq!(
            setting_value_from_text(
                &SettingKind::Enum {
                    variants: vec!["dark".to_string()]
                },
                "dark"
            ),
            None
        );
    }

    fn file(name: &str) -> FileInput {
        FileInput {
            uri: format!("file:///tmp/{name}"),
            display_name: name.into(),
            extension: name.rsplit_once('.').map(|(_, ext)| ext.to_string()),
            is_dir: false,
            mime: None,
        }
    }

    #[test]
    fn visible_file_count_shows_all_when_width_allows() {
        let files = vec![file("a.txt"), file("b.txt"), file("c.txt")];
        assert_eq!(visible_file_count(&files, 800.0), 3);
    }

    #[test]
    fn visible_file_count_keeps_first_and_reports_overflow() {
        let files = vec![
            file("a-very-long-file-name.txt"),
            file("b-very-long-file-name.txt"),
            file("c-very-long-file-name.txt"),
        ];
        assert_eq!(visible_file_count(&files, 120.0), 1);
    }

    #[test]
    fn estimated_label_width_treats_cjk_as_double_width() {
        assert!(estimated_label_width("截图.png") > estimated_label_width("ab.png"));
    }

    #[test]
    fn split_tile_title_keeps_short_name_on_one_line() {
        assert_eq!(
            split_tile_title("Firefox", 86.5),
            ("Firefox".to_string(), String::new())
        );
    }

    #[test]
    fn split_tile_title_splits_long_name_on_first_space() {
        assert_eq!(
            split_tile_title("Visual Studio Code", 86.5),
            ("Visual".to_string(), "Studio Code".to_string())
        );
    }

    #[test]
    fn split_tile_title_without_space_stays_on_first_line() {
        assert_eq!(
            split_tile_title("一个非常非常长的无空格标题", 40.0),
            ("一个非常非常长的无空格标题".to_string(), String::new())
        );
    }

    #[test]
    fn tile_icon_size_leaves_equal_padding_and_layer_gaps() {
        // 86.5 - 2*6(padding) - 2*2(layer gap) - 2*14(text) = 42.5
        assert!((tile_icon_size(86.5) - 42.5).abs() < 0.001);
        // 极端窄方块下图标不再继续压缩到不可见。
        assert_eq!(tile_icon_size(56.0), 16.0);
    }

    #[test]
    fn recent_tile_uses_action_title() {
        let entry = flick_domain::RecentEntry {
            action_id: flick_domain::ActionId::from_static("demo.a"),
            title: "A".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 0,
        };
        assert_eq!(recent_tile_title(&entry), "A");
    }

    #[test]
    fn running_invocation_hides_result_rows() {
        assert!(should_show_running_row(Some(flick_domain::InvocationId::new())));
        assert!(!should_show_running_row(None));
    }

    #[test]
    fn result_tile_radius_matches_search_box() {
        assert_eq!(RESULT_TILE_RADIUS, 13.0);
    }

    #[test]
    fn raster_image_path_recognizes_common_bitmap_extensions() {
        assert!(is_raster_image_path(Path::new("/tmp/firefox.PNG")));
        assert!(is_raster_image_path(Path::new("/tmp/icon.jpeg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon.svg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon")));
    }

    #[test]
    fn split_title_by_range_splits_middle() {
        let split = split_title_by_range("系统信息面板", Some((2, 4)));
        assert_eq!(
            split,
            Some(("系统".to_string(), "信息".to_string(), "面板".to_string()))
        );
    }

    #[test]
    fn split_title_by_range_handles_prefix_and_suffix() {
        assert_eq!(
            split_title_by_range("abc", Some((0, 1))),
            Some((String::new(), "a".to_string(), "bc".to_string()))
        );
        assert_eq!(
            split_title_by_range("abc", Some((2, 3))),
            Some(("ab".to_string(), "c".to_string(), String::new()))
        );
    }

    #[test]
    fn split_title_by_range_rejects_invalid_ranges() {
        assert_eq!(split_title_by_range("abc", None), None);
        assert_eq!(split_title_by_range("abc", Some((1, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((2, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((0, 4))), None);
        // 按字符而非字节切分：中文 2 个字符 = 6 字节，区间仍按字符计。
        assert_eq!(
            split_title_by_range("中文标题", Some((0, 2))),
            Some((String::new(), "中文".to_string(), "标题".to_string()))
        );
    }

    #[test]
    fn setting_variant_label_displays_default_for_gpui() {
        assert_eq!(setting_variant_label("gpui"), "default");
        assert_eq!(setting_variant_label("adwaita"), "adwaita");
    }
}
