//! 独立主页窗口的状态、事件与纯规则。
//!
//! 设计文档《主页拆窗设计》§5：主页从搜索面板中拆出后，页面、快照、请求序号、
//! 错误/提示、滚动位置与进行中的调用都由本模块的 [`HomeWindowState`] 持有，
//! 不再放进搜索面板的 `AppState`。本模块只做状态与规则，不引入渲染。
use std::time::{Duration, Instant};

use gpui_kit::component::input::InputState;
use gpui_kit::{AppContext, Context, Entity, FocusHandle, IntoElement, Render, Subscription, Task, Window};
use flick_domain::{ActionId, ActionInput, ActionOutcome, HomeSnapshot, HomeTab, InvocationId, UiToHost};
use crate::view::CloseHomeWindow;

use crate::home::{HOME_REFRESH_THROTTLE_MS, HomePage};

/// 主页窗口默认宽度（逻辑像素）。
pub(crate) const HOME_WINDOW_DEFAULT_WIDTH: f32 = 900.0;
/// 主页窗口默认高度（逻辑像素）。
pub(crate) const HOME_WINDOW_DEFAULT_HEIGHT: f32 = 640.0;
/// 主页窗口最小宽度，避免缩放后内容不可用。
pub(crate) const HOME_WINDOW_MIN_WIDTH: f32 = 640.0;
/// 主页窗口最小高度。
pub(crate) const HOME_WINDOW_MIN_HEIGHT: f32 = 420.0;

/// 动作缺少必填输入时，主页页内补参所需的上下文。
///
/// [`ActionOutcome::NeedsInput`] 只带字段名/标题/占位符/预填，跨 IPC 后已经
/// 丢失 `InvocationResult::NeedsInput` 里的提交目标，因此这里记住原
/// `action_id`，提交时用同一个动作重新发起调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NeedsInputPrompt {
    /// 需要补参的动作。
    pub(crate) action_id: ActionId,
    /// 输入框标题。
    pub(crate) label: String,
    /// 输入框占位符。
    pub(crate) placeholder: String,
    /// 预填文本。
    pub(crate) prefill: String,
}

/// 主页窗口状态。
#[derive(Debug)]
pub(crate) struct HomeWindowState {
    /// 当前页面。
    pub(crate) page: HomePage,
    /// 最近一次成功拉取的快照。
    pub(crate) snapshot: Option<HomeSnapshot>,
    /// 最近一次请求序号；响应小于它即视为过期。
    pub(crate) request_id: u64,
    /// 快照失败原因。
    pub(crate) error: Option<String>,
    /// 一次性提示（动作结果、备份入口等）。
    pub(crate) notice: Option<String>,
    /// 内容区滚动位置。
    pub(crate) scroll: f32,
    /// 进行中的主页动作调用。
    pub(crate) active_invocation: Option<InvocationId>,
    /// 进行中调用对应的动作；补参时用它重新发起同一动作。
    pub(crate) active_action: Option<ActionId>,
    /// 上次重拉时间，用于设置变更的节流。
    pub(crate) last_refresh: Option<Instant>,
    /// 等待补参的输入提示。
    pub(crate) pending_input: Option<NeedsInputPrompt>,
}

impl HomeWindowState {
    /// 以指定页签创建状态；`request_id` 从 0 开始。
    pub(crate) fn new(tab: HomeTab) -> Self {
        Self {
            page: tab.into(),
            snapshot: None,
            request_id: 0,
            error: None,
            notice: None,
            scroll: 0.0,
            active_invocation: None,
            active_action: None,
            last_refresh: None,
            pending_input: None,
        }
    }

    /// 递增并返回新的请求序号。
    pub(crate) fn next_request_id(&mut self) -> u64 {
        self.request_id = self.request_id.saturating_add(1);
        self.request_id
    }

    /// 处理一个主页事件，返回需要宿主或窗口执行的效果。
    pub(crate) fn update(&mut self, event: HomeEvent, now: Instant) -> Vec<HomeEffect> {
        match event {
            HomeEvent::Open(tab) => {
                self.page = tab.into();
                self.snapshot = None;
                self.error = None;
                self.notice = None;
                self.scroll = 0.0;
                self.active_invocation = None;
                self.pending_input = None;
                let request_id = self.next_request_id();
                vec![HomeEffect::Send(UiToHost::HomeRequest { request_id })]
            }
            HomeEvent::SelectPage(page) => {
                if self.page == page {
                    return Vec::new();
                }
                self.page = page;
                self.scroll = 0.0;
                self.notice = None;
                Vec::new()
            }
            HomeEvent::Refresh => {
                let request_id = self.next_request_id();
                vec![HomeEffect::Send(UiToHost::HomeRequest { request_id })]
            }
            HomeEvent::Snapshot {
                request_id,
                snapshot,
            } => {
                if request_id != self.request_id {
                    return Vec::new();
                }
                self.snapshot = Some(snapshot);
                self.error = None;
                Vec::new()
            }
            HomeEvent::SnapshotFailed {
                request_id,
                message,
            } => {
                if request_id != self.request_id {
                    return Vec::new();
                }
                self.error = Some(message);
                Vec::new()
            }
            HomeEvent::SettingsChanged { namespace } => {
                if self.page != HomePage::Preferences || namespace.is_empty() {
                    return Vec::new();
                }
                let elapsed = self
                    .last_refresh
                    .map(|last| now.saturating_duration_since(last))
                    .unwrap_or(Duration::MAX);
                if elapsed < Duration::from_millis(HOME_REFRESH_THROTTLE_MS) {
                    return Vec::new();
                }
                self.last_refresh = Some(now);
                let request_id = self.next_request_id();
                vec![HomeEffect::Send(UiToHost::HomeRequest { request_id })]
            }
            HomeEvent::InvokeAction { action_id } => {
                let invocation_id = InvocationId::new();
                self.active_invocation = Some(invocation_id);
                self.active_action = Some(action_id.clone());
                self.notice = None;
                self.pending_input = None;
                vec![HomeEffect::Send(UiToHost::InvokeAction {
                    invocation_id,
                    action_id,
                    input: ActionInput::plain_text(String::new()),
                })]
            }
            HomeEvent::InvocationCompleted {
                invocation_id,
                outcome,
            } => {
                if self.active_invocation != Some(invocation_id) {
                    return Vec::new();
                }
                self.active_invocation = None;
                match outcome {
                    ActionOutcome::NeedsInput {
                        label,
                        placeholder,
                        prefill,
                        ..
                    } => {
                        // `ActionOutcome` 已丢失提交目标，这里用发起调用时记住的动作。
                        let Some(action_id) = self.active_action.clone() else {
                            return Vec::new();
                        };
                        self.pending_input = Some(NeedsInputPrompt {
                            action_id,
                            label,
                            placeholder,
                            prefill,
                        });
                    }
                    other => self.notice = outcome_notice(&other),
                }
                Vec::new()
            }
            HomeEvent::SubmitNeedsInput { text } => {
                let Some(prompt) = self.pending_input.take() else {
                    return Vec::new();
                };
                let invocation_id = InvocationId::new();
                self.active_invocation = Some(invocation_id);
                vec![HomeEffect::Send(UiToHost::InvokeAction {
                    invocation_id,
                    action_id: prompt.action_id,
                    input: ActionInput::plain_text(text),
                })]
            }
            HomeEvent::DismissNotice => {
                self.notice = None;
                Vec::new()
            }
            HomeEvent::WindowClosed => Vec::new(),
        }
    }
}

/// 主页窗口事件。
#[derive(Debug, Clone)]
pub(crate) enum HomeEvent {
    /// 打开主页并定位到指定页签。
    Open(HomeTab),
    /// 左侧导航切换页面。
    SelectPage(HomePage),
    /// 手动刷新快照。
    Refresh,
    /// 宿主返回快照。
    Snapshot {
        /// 对应请求序号。
        request_id: u64,
        /// 快照内容。
        snapshot: HomeSnapshot,
    },
    /// 宿主返回快照失败。
    SnapshotFailed {
        /// 对应请求序号。
        request_id: u64,
        /// 失败原因。
        message: String,
    },
    /// 设置命名空间发生变化。
    SettingsChanged {
        /// 变化的命名空间。
        namespace: String,
    },
    /// 执行一个主页动作。
    InvokeAction {
        /// 目标动作。
        action_id: ActionId,
    },
    /// 动作调用完成。
    InvocationCompleted {
        /// 调用标识。
        invocation_id: InvocationId,
        /// 调用结果。
        outcome: ActionOutcome,
    },
    /// 提交页内补参文本。
    SubmitNeedsInput {
        /// 用户输入。
        text: String,
    },
    /// 关闭一次性提示。
    DismissNotice,
    /// 窗口已关闭。
    WindowClosed,
}

/// 主页窗口需要执行的效果。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HomeEffect {
    /// 向宿主发送一条协议消息。
    Send(UiToHost),
    /// 延迟若干毫秒后重拉快照（节流用）。
    StartRefresh {
        /// 延迟毫秒数。
        delay_ms: u64,
    },
}

/// 主页窗口视图：持有纯状态、主题与对宿主的通道。
///
/// 渲染逻辑分布在 `view/home.rs` 与 `view/settings.rs` 的
/// `impl HomeWindowView` 块中；本文件只提供骨架与事件入口。
pub(crate) struct HomeWindowView {
    /// 纯状态（页面、快照、调用追踪等）。
    pub(crate) state: HomeWindowState,
    /// 主题度量。
    pub(crate) metrics: crate::theme::Metrics,
    /// 当前主题快照。
    pub(crate) theme: flick_domain::theme::ThemeSnapshot,
    /// 发送协议消息给宿主的通道。
    pub(crate) host_tx: tokio::sync::mpsc::UnboundedSender<UiToHost>,
    /// 把「主页发起的调用 id」上报给应用泵，用于把完成结果路由回主页。
    pub(crate) home_active_tx: tokio::sync::mpsc::UnboundedSender<InvocationId>,
    /// 请求关闭主页窗口的通道。
    pub(crate) home_close_tx: tokio::sync::mpsc::UnboundedSender<()>,
    pub(crate) home_inputs: std::collections::HashMap<String, Entity<InputState>>,
    /// 后台刷新任务（节流定时器）；`Task` 弃置即取消，保存以保住定时器。
    pub(crate) _refresh_tasks: Vec<Task<()>>,
    /// 设置页控件订阅。
    pub(crate) _subscriptions: Vec<Subscription>,
    /// 补参输入框；`pending_input` 出现时挂在补参卡上。
    pub(crate) needs_input: Entity<InputState>,
    /// 正在采集快捷键的设置键。
    pub(crate) capturing_accelerator: Option<flick_domain::SettingKey>,
    /// 窗口焦点句柄。
    pub(crate) focus_handle: FocusHandle,
}

impl HomeWindowView {
    /// 创建视图；按页签重置状态并立即请求一次快照。
    pub(crate) fn new(
        host_tx: tokio::sync::mpsc::UnboundedSender<UiToHost>,
        home_active_tx: tokio::sync::mpsc::UnboundedSender<InvocationId>,
        home_close_tx: tokio::sync::mpsc::UnboundedSender<()>,
        tab: HomeTab,
        theme: flick_domain::theme::ThemeSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let metrics = crate::theme::resolve(&theme).1;
        let mut this = Self {
            state: HomeWindowState::new(tab),
            metrics,
            theme,
            host_tx,
            home_active_tx,
            home_close_tx,
            home_inputs: std::collections::HashMap::new(),
            needs_input: cx.new(|cx| InputState::new(window, cx)),
            _refresh_tasks: Vec::new(),
            _subscriptions: Vec::new(),
            capturing_accelerator: None,
            focus_handle,
        };
        this.dispatch_home(HomeEvent::Open(tab), window, cx);
        // 窗口创建即聚焦，保证键盘输入直达主页。
        window.focus(&this.focus_handle, cx);
        this
    }

    /// 处理一条主页事件：先更新纯状态，再执行产出的效果。
    pub(crate) fn dispatch_home(
        &mut self,
        event: HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effects = self.state.update(event, Instant::now());
        for effect in &effects {
            match effect {
                HomeEffect::Send(message) => {
                    // 主页发起的调用 id 上报给泵，让完成结果能路由回本窗口。
                    if let UiToHost::InvokeAction { invocation_id, .. } = message {
                        let _ = self.home_active_tx.send(*invocation_id);
                    }
                    let _ = self.host_tx.send(message.clone());
                }
                HomeEffect::StartRefresh { delay_ms } => {
                    let delay_ms = *delay_ms;
                    let task = cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(delay_ms))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.dispatch_home(HomeEvent::Refresh, window, cx);
                        });
                    });
                    // Task 弃置即取消，保存以保住定时器。
                    self._refresh_tasks.push(task);
                }
            }
        }
        cx.notify();
        // 补参提示刚出现时写入预填文本；已聚焦或已有内容时不覆盖。
        if let Some(prompt) = self.state.pending_input.clone() {
            self.needs_input.update(cx, |input, cx| {
                let current = input.value().to_string();
                if current.is_empty() || current == prompt.prefill {
                    input.set_value(prompt.prefill.clone(), window, cx);
                }
            });
        }
    }
    pub(crate) fn on_close_home(
        &mut self,
        _: &CloseHomeWindow,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let _ = self.home_close_tx.send(());
    }

    /// 主题变化：更新快照与度量，并同步 gpui-kit 组件全局主题。
    pub(crate) fn set_theme(
        &mut self,
        theme: flick_domain::theme::ThemeSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme = theme;
        let (_, metrics) = crate::theme::resolve(&self.theme);
        self.metrics = metrics;
        crate::theme::apply_component_theme(&self.theme, Some(window), cx);
        cx.notify();
    }
}

impl Render for HomeWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ui, _) = crate::theme::resolve(&self.theme);
        self.render_home_window_root(window, &ui, cx)
    }
}

/// 把动作结果转成主页上的一行提示；无需提示的结果返回 `None`。
pub(crate) fn outcome_notice(outcome: &ActionOutcome) -> Option<String> {
    match outcome {
        ActionOutcome::Notice { message } => Some(message.clone()),
        ActionOutcome::Text(text) => Some(text.clone()),
        ActionOutcome::Url(url) => Some(format!("已打开 {url}")),
        ActionOutcome::File(file) => Some(format!("已处理 {}", file.display_name)),
        ActionOutcome::Data(_) => Some("动作已完成".to_string()),
        ActionOutcome::Error(error) => Some(format!("动作失败：{error}")),
        ActionOutcome::NeedsInput { .. } | ActionOutcome::OpenSurface { .. } => None,
    }
}

/// 计算主页窗口在给定显示器上的边界。
///
/// `display` 是 `(origin_x, origin_y, width, height)`。返回同样的四元组，
/// 宽高优先取默认尺寸，显示器过小时收缩到「显示器尺寸减边距」，并保证不
/// 超过显示器底边。
pub(crate) fn home_window_bounds(display: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let (origin_x, origin_y, display_w, display_h) = display;
    let avail_w = (display_w - 40.0).max(1.0);
    let avail_h = (display_h - 80.0).max(1.0);
    let width = HOME_WINDOW_DEFAULT_WIDTH
        .min(avail_w)
        .max(HOME_WINDOW_MIN_WIDTH.min(avail_w));
    let height = HOME_WINDOW_DEFAULT_HEIGHT
        .min(avail_h)
        .max(HOME_WINDOW_MIN_HEIGHT.min(avail_h));
    let x = origin_x + (display_w - width) / 2.0;
    let y = origin_y + 40.0;
    let max_y = origin_y + display_h - height;
    let y = if max_y < origin_y { origin_y } else { y.min(max_y) };
    (x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空快照，字段与 `flick_domain::HomeSnapshot` 当前定义保持一致。
    fn sample_snapshot() -> HomeSnapshot {
        HomeSnapshot {
            plugins: Vec::new(),
            shortcuts: Vec::new(),
            actions: Vec::new(),
            settings: Vec::new(),
            recent: Vec::new(),
            paths: Vec::new(),
            plugin_failures: Vec::new(),
            themes: Vec::new(),
        }
    }

    #[test]
    fn open_emits_home_request_and_selects_tab_page() {
        let mut state = HomeWindowState::new(HomeTab::Overview);
        let effects = state.update(HomeEvent::Open(HomeTab::Preferences), Instant::now());
        assert_eq!(state.page, HomePage::Preferences);
        assert_eq!(
            effects,
            vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 1 })]
        );
    }

    #[test]
    fn select_page_resets_scroll_without_protocol() {
        let mut state = HomeWindowState::new(HomeTab::Overview);
        state.scroll = 120.0;
        let effects = state.update(HomeEvent::SelectPage(HomePage::Plugins), Instant::now());
        assert_eq!(state.page, HomePage::Plugins);
        assert_eq!(state.scroll, 0.0);
        assert!(effects.is_empty());
    }

    #[test]
    fn stale_snapshot_is_ignored() {
        let mut state = HomeWindowState::new(HomeTab::Overview);
        let _ = state.update(HomeEvent::Open(HomeTab::Overview), Instant::now());
        let effects = state.update(
            HomeEvent::Snapshot {
                request_id: 0,
                snapshot: sample_snapshot(),
            },
            Instant::now(),
        );
        assert!(effects.is_empty());
        assert!(state.snapshot.is_none());
    }

    #[test]
    fn settings_changed_throttles_refresh_and_emits_request() {
        let mut state = HomeWindowState::new(HomeTab::Preferences);
        let now = Instant::now();
        let _ = state.update(HomeEvent::Open(HomeTab::Preferences), now);
        let first = state.update(
            HomeEvent::SettingsChanged {
                namespace: "core".into(),
            },
            now,
        );
        let second = state.update(
            HomeEvent::SettingsChanged {
                namespace: "core".into(),
            },
            now + Duration::from_millis(50),
        );
        let third = state.update(
            HomeEvent::SettingsChanged {
                namespace: "core".into(),
            },
            now + Duration::from_millis(HOME_REFRESH_THROTTLE_MS + 1),
        );
        assert_eq!(
            first,
            vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 2 })]
        );
        assert!(second.is_empty());
        assert_eq!(
            third,
            vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 3 })]
        );
    }

    #[test]
    fn invoke_action_tracks_invocation_and_needs_input_keeps_action_id() {
        let mut state = HomeWindowState::new(HomeTab::Actions);
        let action_id = ActionId::from_static("demo.action");
        let effects = state.update(
            HomeEvent::InvokeAction {
                action_id: action_id.clone(),
            },
            Instant::now(),
        );
        let invocation_id = match effects.as_slice() {
            [HomeEffect::Send(UiToHost::InvokeAction { invocation_id, .. })] => *invocation_id,
            other => panic!("expected InvokeAction, got {other:?}"),
        };
        assert_eq!(state.active_invocation, Some(invocation_id));
        let _ = state.update(
            HomeEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "q".into(),
                    label: "关键词".into(),
                    placeholder: "输入".into(),
                    prefill: "pre".into(),
                },
            },
            Instant::now(),
        );
        assert!(state.active_invocation.is_none());
        assert_eq!(
            state.pending_input.as_ref().map(|p| p.action_id.clone()),
            Some(action_id.clone())
        );
        let effects = state.update(
            HomeEvent::SubmitNeedsInput {
                text: "next".into(),
            },
            Instant::now(),
        );
        assert!(
            matches!(effects.as_slice(), [HomeEffect::Send(UiToHost::InvokeAction { action_id: id, input, .. })] if id == &action_id && input.text == "next")
        );
    }

    #[test]
    fn needs_input_prompt_renders_label_and_submit_action() {
        let mut state = HomeWindowState::new(HomeTab::Actions);
        let action_id = ActionId::from_static("demo.action");
        let _ = state.update(
            HomeEvent::InvokeAction {
                action_id: action_id.clone(),
            },
            Instant::now(),
        );
        let invocation_id = match &state.active_invocation {
            Some(id) => *id,
            None => panic!("expected active invocation"),
        };
        let _ = state.update(
            HomeEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "q".into(),
                    label: "关键词".into(),
                    placeholder: "输入关键词".into(),
                    prefill: "pre".into(),
                },
            },
            Instant::now(),
        );
        let prompt = state.pending_input.as_ref().expect("pending input set");
        assert_eq!(prompt.label, "关键词");
        assert_eq!(prompt.placeholder, "输入关键词");
        assert_eq!(prompt.prefill, "pre");
        assert_eq!(prompt.action_id, action_id);
        // 提交后补参提示被消费，不允许残留。
        let _ = state.update(
            HomeEvent::SubmitNeedsInput { text: "x".into() },
            Instant::now(),
        );
        assert!(state.pending_input.is_none());
    }

    #[test]
    fn home_window_bounds_centers_and_clamps_to_display() {
        let (x, y, w, h) = home_window_bounds((0.0, 0.0, 1280.0, 720.0));
        assert_eq!(w, 900.0);
        assert_eq!(h, 640.0);
        assert_eq!(x, 190.0);
        assert_eq!(y, 40.0);
    }

    #[test]
    fn home_window_bounds_shrinks_when_display_is_small() {
        let (x, y, w, h) = home_window_bounds((100.0, 80.0, 700.0, 500.0));
        assert_eq!(w, 660.0);
        assert_eq!(h, 420.0);
        assert_eq!(x, 120.0);
        assert_eq!(y, 120.0);
    }
}
