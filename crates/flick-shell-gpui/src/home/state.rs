//! 主页窗口状态与事件规则（纯逻辑，不渲染）。
use std::time::{Duration, Instant};

use flick_domain::{
    ActionId, ActionInput, ActionOutcome, Entry, EntryInvocation, HomeSnapshot, HomeTab,
    InvocationId, UiToHost,
};

use super::page::HOME_REFRESH_THROTTLE_MS;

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
    pub(crate) page: HomeTab,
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
            page: tab,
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
                self.page = tab;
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
                if self.page != HomeTab::Preferences || namespace.is_empty() {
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
            HomeEvent::InvokeAction {
                action_id,
                item_id,
                handle,
                title,
            } => {
                let invocation_id = InvocationId::new();
                self.active_invocation = Some(invocation_id);
                self.active_action = Some(action_id.clone());
                self.notice = None;
                self.pending_input = None;
                // 最近使用条目：还原它绑定的输入（含 `fields`，例如应用的 `id`），
                // 否则重执行会退化成「无输入」错误路径（apps 就变成返回空数组）。
                let item_id = item_id.unwrap_or_default();
                let input = handle
                    .and_then(|json| serde_json::from_str::<ActionInput>(&json).ok())
                    .unwrap_or_else(|| ActionInput::plain_text(String::new()));
                let display = (!item_id.is_empty()).then(|| flick_domain::EntryDisplay {
                    title: title.unwrap_or_default(),
                    subtitle: None,
                    icon: None,
                    badge: None,
                    plugin_id: None,
                    plugin_name: None,
                });
                vec![HomeEffect::Send(UiToHost::Invoke {
                    generation: None,
                    result_id: String::new(),
                    invocation_id,
                    entry: Entry::Invocation(EntryInvocation {
                        action_id,
                        item_id,
                        input,
                        display,
                    }),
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
                vec![HomeEffect::Send(UiToHost::Invoke {
                    generation: None,
                    result_id: String::new(),
                    invocation_id,
                    entry: Entry::Invocation(EntryInvocation {
                        action_id: prompt.action_id,
                        item_id: String::new(),
                        input: ActionInput::plain_text(text),
                        display: None,
                    }),
                })]
            }
            HomeEvent::DismissNotice => {
                self.notice = None;
                Vec::new()
            }
        }
    }
}

/// 主页窗口事件。
#[derive(Debug, Clone)]
pub(crate) enum HomeEvent {
    /// 打开主页并定位到指定页签。
    Open(HomeTab),
    /// 左侧导航切换页面。
    SelectPage(HomeTab),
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
        /// 最近使用条目绑定的 item id（普通动作/动作列表为 `None`）。
        item_id: Option<String>,
        /// 最近使用条目绑定的不透明输入句柄（`ActionInput` JSON）；重执行时反序列化。
        handle: Option<String>,
        /// 展示覆盖（标题等），来自最近使用记录；可缺省。
        title: Option<String>,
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
}

/// 主页窗口需要执行的效果。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HomeEffect {
    /// 向宿主发送一条协议消息。
    Send(UiToHost),
}

/// 把动作结果转成主页上的一行提示；无需提示的结果返回 `None`。
pub(crate) fn outcome_notice(outcome: &ActionOutcome) -> Option<String> {
    match outcome {
        // 通知由守护进程转成系统通知，主页不再显示。
        ActionOutcome::Notice { .. } => None,
        ActionOutcome::Text(text) => Some(text.clone()),
        ActionOutcome::Url(url) => Some(format!("已打开 {url}")),
        ActionOutcome::File(file) => Some(format!("已处理 {}", file.display_name)),
        ActionOutcome::Data(_) => Some("动作已完成".to_string()),
        ActionOutcome::Error(error) => Some(format!("动作失败：{error}")),
        ActionOutcome::NeedsInput { .. } | ActionOutcome::OpenSurface { .. } => None,
    }
}

