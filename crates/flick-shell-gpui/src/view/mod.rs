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
use crate::theme::{self, BUTTON_RADIUS, CARD_RADIUS, Metrics};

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
    detach_tx: mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
    /// 主题变更广播：通知应用级泵同步所有独立窗口。
    theme_tx: mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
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
        detach_tx: mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
        theme_tx: mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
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
    pub fn set_theme(&mut self, theme: flick_domain::theme::ThemeSnapshot, cx: &mut Context<Self>) {
        self.state.theme = theme;
        if let Some((_, native)) = self.native.as_ref() {
            let style = crate::detached::surface_style(&self.state.theme);
            if let Some(apply) = native.apply_theme_snapshot.as_ref() {
                apply(cx, &self.state.theme, &style);
            } else if let Some(apply) = native.apply_theme.as_ref() {
                apply(cx, self.state.theme.mode, &style);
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
                    let _ = self.detach_tx.send((payload, self.state.theme.clone()));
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
        theme::apply_component_theme(&self.state.theme, Some(window), cx);
        let _ = self.theme_tx.send(self.state.theme.clone());
        // 持久化到设置系统：宿主写库成功后会广播 `ThemeChanged` 给所有窗口。
        let _ = self.host_tx.send(UiToHost::SetTheme {
            mode: self.state.theme.mode.into(),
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

        let (ui, _metrics) = theme::resolve(&self.state.theme);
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
            // 搜索视图使用独立「搜索框」背景；主页与独立 Surface 仍用面板背景。
            .bg(col(if self.state.view == PanelView::Search {
                ui.search_box_bg
            } else {
                ui.panel_bg
            }))
            .text_color(col(ui.text))
            .rounded(px(self.metrics.radius_panel))
            // 搜索视图的上下左右内边距统一为 `padding_h`，让输入区、结果区
            // 与面板四条边的距离完全一致。
            .px(px(self.metrics.padding_h));
        if self.state.view == PanelView::Search {
            panel = panel
                .border_1()
                .border_color(col(ui.search_box_border))
                // 顶部与结果到下边框使用同一 token，避免输入区离上边缘过远。
                .pt(px(self.metrics.padding_bottom))
                .pb(px(self.metrics.padding_h));
        }
        if has_body && self.state.view != PanelView::Search {
            panel = panel.pb(px(self.metrics.padding_bottom));
        }

        // 统一搜索框（设计文档 §4.2）：搜索视图下按 `search_disabled` 分四态渲染。
        // 主页视图整条不画，搜索框的进入/返回由主页自身的导航承担。
        if self.state.view == PanelView::Search {
            let search_disabled = crate::app::search_disabled(&self.state);
            let surface_identity = crate::app::surface_display(&self.state.panel);
            // 搜索图标与输入框等高：按钮尺寸与 SVG 尺寸都取 `input_height`。
            let search_icon_size = self.metrics.input_height;
            let icon_button = div()
                .id("flick-search-icon")
                .w(px(search_icon_size))
                .h(px(search_icon_size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(self.metrics.radius_input))
                .cursor_pointer()
                .hover(|style| style.bg(col(ui.hover_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dispatch(UiEvent::OpenHome, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(render_svg_image(SEARCH_ICON, search_icon_size));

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
                                // 与搜索输入框占位文字保持一致。
                                .text_size(px(16.0))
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
                .rounded(px(self.metrics.radius_input))
                .border_1()
                .border_color(col(ui.input_border))
                .bg(col(ui.input_bg))
                .text_color(col(ui.text))
                .cleanable(!search_disabled)
                .disabled(search_disabled)
                .with_size(gpui_kit::component::Size::Large)
                .w_full()
                // 输入框左右内边距与面板 padding 使用同一 token。
                .px(px(self.metrics.padding_h))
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
            // 左侧图标/关闭按钮占用的宽度，在右侧留出等宽空白，
            // 让输入框（以及提示文字）在搜索框整体中保持视觉居中。
            let leading_width = if self.state.panel.opened_surface().is_some() {
                62.0
            } else {
                search_icon_size
            };
            row = row.child(div().w(px(leading_width)).h(px(1.0)).flex_none());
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
                        .map(|open| (open.from_plugin_id.clone(), open.from_surface_id.clone()))
                        .unwrap_or_default();
                    if needs_create {
                        let host_session = session;
                        let host_tx_close = self.host_tx.clone();
                        let host_tx_nav = self.host_tx.clone();
                        let host_tx_back = self.host_tx.clone();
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
                        };
                        let theme_snapshot =
                            flick_domain::theme::ThemeSnapshot::builtin(self.state.theme.mode);
                        let init = flick_ui::native::NativeSurfaceInit {
                            plugin_id: &plugin_id,
                            surface_id: &surface_id,
                            params: &params,
                            from_plugin_id: from_plugin_id.as_deref(),
                            from_surface_id: from_surface_id.as_deref(),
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
                        .rounded(px(self.metrics.radius_card))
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
                        .rounded(px(self.metrics.radius_card))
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

mod home;
mod results;
mod settings;
mod widgets;

#[cfg(test)]
mod tests;

pub(crate) use widgets::collect_inputs;
use widgets::*;
