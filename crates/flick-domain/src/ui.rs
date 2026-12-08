//! UI ↔ Host 通信协议。

use crate::action::{ActionInput, ActionOutcome};
use crate::execution::ExecutionEventKind;
use crate::home::{HomeSnapshot, HomeTab, RecentEntry};
use crate::invocation::{InvocationTarget, SurfaceOpen};
use crate::id::{ActionId, InvocationId, QueryGeneration, SurfaceSessionId};
use crate::input::SearchInputSnapshot;
use crate::search::SearchResult;
use crate::settings::{SettingKey, SettingValue};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// 主题模式，取值与设置系统 `core.theme.mode` 一致。
///
/// 定义在协议层而不是某个外壳里：主题需要经 IPC 在宿主与 UI 之间同步
/// （`HostToUi::ThemeChanged` / `UiToHost::SetTheme`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    /// 暗色主题。
    Dark,
    /// 亮色主题。
    Light,
}

impl ThemeMode {
    /// 设置的序列化取值（`day`/`night` 以外的稳定字符串）。
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    /// 从设置字符串解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dark" => Some(ThemeMode::Dark),
            "light" => Some(ThemeMode::Light),
            _ => None,
        }
    }

    /// 返回相反的模式。
    pub fn toggled(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// 独立窗口右上角窗口控制按钮的图标风格。
///
/// 取值与设置系统 `core.theme.window_controls` 一致；`Auto` 由外壳按当前
/// 桌面环境解析，宿主与外壳之间只传该枚举，不传裸字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WindowControlStyle {
    /// 按当前桌面环境自动选择。
    #[default]
    Auto,
    /// gpui-kit 内置图标。
    Gpui,
    /// Adwaita 风格（GNOME 默认）。
    Adwaita,
    /// Breeze 风格（KDE 默认）。
    Breeze,
    /// Materia 风格。
    Materia,
    /// macOS 红黄绿圆点风格。
    OsxArc,
    /// Vimix 风格。
    Vimix,
    /// WhiteSur 风格。
    WhiteSur,
    /// Windwood 风格（Ubuntu 默认）。
    Windwood,
}

impl WindowControlStyle {
    /// 设置系统中的稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            WindowControlStyle::Auto => "auto",
            WindowControlStyle::Gpui => "gpui",
            WindowControlStyle::Adwaita => "adwaita",
            WindowControlStyle::Breeze => "breeze",
            WindowControlStyle::Materia => "materia",
            WindowControlStyle::OsxArc => "osx-arc",
            WindowControlStyle::Vimix => "vimix",
            WindowControlStyle::WhiteSur => "whitesur",
            WindowControlStyle::Windwood => "windwood",
        }
    }

    /// 从设置字符串解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(WindowControlStyle::Auto),
            "gpui" => Some(WindowControlStyle::Gpui),
            "adwaita" => Some(WindowControlStyle::Adwaita),
            "breeze" => Some(WindowControlStyle::Breeze),
            "materia" => Some(WindowControlStyle::Materia),
            "osx-arc" => Some(WindowControlStyle::OsxArc),
            "vimix" => Some(WindowControlStyle::Vimix),
            "whitesur" => Some(WindowControlStyle::WhiteSur),
            "windwood" => Some(WindowControlStyle::Windwood),
            _ => None,
        }
    }

    /// 设置页展示的合法枚举值列表。
    pub fn setting_variants() -> Vec<String> {
        [
            WindowControlStyle::Auto,
            WindowControlStyle::Gpui,
            WindowControlStyle::Adwaita,
            WindowControlStyle::Breeze,
            WindowControlStyle::Materia,
            WindowControlStyle::OsxArc,
            WindowControlStyle::Vimix,
            WindowControlStyle::WhiteSur,
            WindowControlStyle::Windwood,
        ]
        .into_iter()
        .map(|style| style.as_str().to_string())
        .collect()
    }
}

// ─── UI 意图（来自 Portal / 外部触发器）─────────────────────────────

/// 用于控制 Flick 自身 UI 状态的意图。
///
/// 这些不是动作调用。Portal 的 `show-search` 会产生一个
/// `UiIntent::ShowSearchPanel`，协调器将其转换为
/// `HostToUi::ShowSearchPanel` 消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UiIntent {
    ShowSearchPanel {
        activation_token: Option<String>,
    },
    /// 唤起面板并直接进入主页的指定页签（系统托盘「主页」「设置」用）。
    ShowHome {
        /// 目标页签。
        tab: HomeTab,
    },
    HideSearchPanel,
    /// 切换搜索面板：不可见则唤起、可见则收起。全局快捷键使用此语义。
    ToggleSearchPanel,
}

impl UiIntent {
    /// 此意图是否表示一次动作调用（永远不会）。
    pub fn is_action_invocation(&self) -> bool {
        false
    }
}

// ─── UI → Host 消息 ──────────────────────────────────────────────────────

/// 从 UI 发往 Host（协调器）的消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiToHost {
    /// 查询文本或附件已变化；携带 UI 采集到的完整输入快照。
    QueryChanged {
        generation: QueryGeneration,
        input: SearchInputSnapshot,
    },
    /// 用户选择了一个结果行进行调用。
    ///
    /// `generation` 与 `result_id` 用于候选身份校验：宿主只接受属于当前
    /// 查询代次、且仍在最近一次结果集中的候选（设计文档 §12.2-3）。
    Invoke {
        /// 该候选所属的查询代次。
        generation: QueryGeneration,
        /// 结果行的稳定标识（`RouteItem::item_id` / `SearchResult::id`）。
        result_id: String,
        /// 本次调用标识。
        invocation_id: InvocationId,
        /// 点击后要执行的唯一目标（Action 或 Surface）。
        target: InvocationTarget,
    },
    /// 用户激活了一个搜索阶段 Execution 项。
    ///
    /// # 为什么不用 [`Self::Invoke`]
    ///
    /// Execution 项不是注册表里的独立 Action：它由某个 `search_invocable`
    /// Action 在搜索阶段返回 `ActionOutcome::Data` 后，被 Runtime 展开成
    /// 多行结果（见 `ActionRuntime::execution_route_items`）。这些行只有
    /// 父 Action 定义的 `item_id`，没有可独立调用的 `ActionId`，因此不能
    /// 走 `Invoke` 的「按目标调用」语义，而要发这条消息请父 Action 自己解释。
    ///
    /// # 往返路径
    ///
    /// 1. UI 发出本消息；
    /// 2. 协调器按 `generation` 校验代次，旧代次的激活直接丢弃
    ///    （那些行已被新查询替换）；
    /// 3. 协调器调用 `ActionRuntime::execution_event`，后者把事件转交父
    ///    Action 的 `execution_event`（30 秒超时）；
    /// 4. 父 Action 返回 `Ok(Some(outcome))` 时，协调器以本消息的
    ///    `invocation_id` 回送 [`HostToUi::InvocationCompleted`]；
    ///    返回 `Ok(None)` 表示父 Action 未实现该事件，属于 no-op，
    ///    **不回送错误**；返回 `Err` 或超时只记 warn 日志并丢弃。
    ///
    /// # 校验责任
    ///
    /// 与 `Invoke` 不同，这里**没有**候选快照校验：宿主不检查 `item_id`
    /// 是否真实存在于最近一批结果中，只校验代次。条目是否有效由父 Action
    /// 自行判断（找不到就 no-op 或返回错误）。
    ExecutionActivated {
        /// 产生该 Execution 项的查询代次；旧代次的激活必须丢弃。
        generation: QueryGeneration,
        /// 产出该 Execution 项的父 Action；宿主用它定位要转交的 handler。
        parent_action_id: ActionId,
        /// 本次激活使用的调用标识，用于把完成结果对应回 UI。
        ///
        /// 复用父 Action 搜索阶段那次调用的 `ExecutionItem::invocation_id`，
        /// **不是**为本次激活新生成的 id。它只服务于宿主与 UI 的结果关联，
        /// 不会传给父 Action —— `execution_event` 靠 `item_id` 识别条目。
        invocation_id: InvocationId,
        /// 父 Action 定义的结果项标识。
        ///
        /// 父 Action 在展开时没给 `id` 的情况下，Runtime 会生成
        /// `{parent_action_id}:index:{index}` 形式的稳定标识，因此到达 UI
        /// 时通常非空；`None` 只出现在没有走展开的边界场景。
        item_id: Option<String>,
        /// 用户操作类型（当前仅 `Activate`）。
        event: ExecutionEventKind,
    },
    /// 用户取消了一个进行中的调用。
    ///
    /// 协调器只把它转成 `ActionRuntime::cancel`：取消是**协作式**的，
    /// 运行时给 handler 的取消令牌置位后立即返回，不等待 handler 收尾。
    /// 被取消的调用最终会以 [`ActionOutcome::Error`] 的
    /// `ActionError::Cancelled` 收尾，由发起方自己决定如何处理该结果。
    ///
    /// 面板侧的发起点：输入变化使旧调用失效、以及面板关闭（Esc / 隐藏）。
    /// 搜索阶段的批量调用**不走**这条路径 —— 它们由 Runtime 按查询代次
    /// 自动取消，新代次开始即取消上一代次。
    Cancel { invocation_id: InvocationId },
    /// 搜索面板被用户关闭。
    SearchPanelClosed,
    /// 用户关闭了某个 Surface 会话。
    SurfaceClosed { session_id: SurfaceSessionId },
    /// 从当前 Surface 导航到另一个 Surface。
    SurfaceNavigate {
        /// 发起导航的当前 Surface 会话。
        from_session_id: SurfaceSessionId,
        /// 目标 Surface 所属插件 id（必填）：宿主按 `(plugin_id, surface_id)` 精确解析。
        plugin_id: String,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 参数。
        params: std::collections::BTreeMap<String, String>,
    },
    /// 从当前 Surface 返回上一级。
    SurfaceBack {
        /// 发起返回的当前 Surface 会话。
        from_session_id: SurfaceSessionId,
    },
    /// 用户在面板内切换主题（快捷键），要求宿主持久化到
    /// 设置系统 `core.theme.mode`；写入成功后宿主再广播
    /// [`HostToUi::ThemeChanged`] 给所有窗口。
    SetTheme {
        /// 目标主题模式。
        mode: ThemeMode,
    },
    /// 请求一次主页快照。
    ///
    /// `request_id` 由外壳单调递增；外壳只接受不小于当前 `request_id` 的
    /// [`HostToUi::HomeSnapshot`]，用于丢弃过期响应（设计文档 §10）。
    HomeRequest {
        /// 请求序号。
        request_id: u64,
    },
    /// 从主页条目直接执行一个动作。
    ///
    /// 主页条目没有查询代次，因此不复用 [`UiToHost::Invoke`]（后者必须通过
    /// 候选身份校验）。宿主仍会把完成结果回成 [`HostToUi::InvocationCompleted`]。
    InvokeAction {
        /// 本次调用标识。
        invocation_id: InvocationId,
        /// 要执行的动作。
        action_id: ActionId,
        /// 携带的输入（最近使用入口用插件 id 作为纯文本输入）。
        input: ActionInput,
    },
    /// 从主页「最近使用」重新激活一条 provider 结果。
    ///
    /// 没有查询代次，但目标是父动作下的某个 execution item：宿主用
    /// `(parent_action_id, item_id)` 从存储取回 provider 句柄并调用
    /// `execution_event(Activate, ..)`。句柄不下发 UI（防泄漏/防篡改）。
    ActivateExecution {
        /// 本次调用标识。
        invocation_id: InvocationId,
        /// 产出该条目的父动作。
        parent_action_id: ActionId,
        /// 条目在父动作内的稳定 id。
        item_id: String,
    },
    /// 主页偏好设置页写入一个设置值。
    SetSetting {
        /// 目标设置项。
        key: SettingKey,
        /// 新值；类型必须与声明一致，否则宿主拒绝并广播刷新。
        value: SettingValue,
    },
    /// 主页偏好设置页重置一个设置项为声明默认值。
    ResetSetting {
        /// 目标设置项。
        key: SettingKey,
    },
    /// 用户选择一个 `.flick_theme` 文件导入主题。
    ImportTheme {
        /// 用户选择的 `.flick_theme` 文件绝对路径。
        path: String,
    },
    /// 偏好设置页进入/退出快捷键捕获时，请求宿主暂停/恢复全局快捷键。
    ///
    /// 捕获期间必须释放 Portal 会话，否则已注册的全局快捷键会抢走按键，
    /// 窗口收不到 `Alt+Space` 这类组合键，也就无法把它录成新值。
    SuspendShortcuts {
        /// `true` = 释放全部全局绑定；`false` = 按当前配置重新绑定。
        suspended: bool,
    },
    /// 插件在 Surface 运行期请求发一条桌面通知。
    ///
    /// 由守护进程转成 `org.freedesktop.Notifications` 的 `Notify`；外壳自己
    /// 不画通知条。
    Notice {
        /// 通知正文。
        message: String,
    },
    /// 外壳发现某个 Surface 没有注册工厂，无法渲染出内容。
    ///
    /// 事件只陈述事实：要不要弹提示、弹什么，由收事件的一侧决定。默认处理是
    /// 转成一条桌面通知，让用户知道点了没反应不是卡住了。
    SurfaceNotFound {
        /// Surface 所属插件 id；宿主没解析出归属时缺省。
        plugin_id: Option<String>,
        /// 找不到的 Surface id。
        surface_id: String,
    },
}

// ─── Host → UI 消息 ──────────────────────────────────────────────────────

/// 从 Host（协调器）发往 UI 的消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HostToUi {
    /// 守护进程正在停止；外壳必须退出其事件循环。
    Shutdown,
    /// 搜索查询的路由结果。
    Routes {
        generation: QueryGeneration,
        items: Vec<SearchResult>,
    },
    /// 搜索阶段执行项（设计文档 §7.3）。
    ///
    /// 在 [`HostToUi::Routes`] 之后异步补发：`Routes` 只含纯内存路由得到的
    /// action candidates，本事件补充各 Action 的搜索阶段执行结果。
    /// UI 必须按 `generation` 校验，丢弃旧代次的结果。
    ExecutionResults {
        /// 产生这批执行项的查询代次。
        generation: QueryGeneration,
        /// 执行项：`execution` 有值，`target.action_id()` 指向父 Action。
        items: Vec<SearchResult>,
    },
    /// 一次调用已完成。
    ///
    /// `plugin_icon` 携带目标 Action 所属插件在注册时声明的图标
    /// （内联 SVG 或路径），供面板在缺参提示等场景渲染；未声明时为 `None`。
    InvocationCompleted {
        invocation_id: InvocationId,
        outcome: ActionOutcome,
        #[serde(default)]
        plugin_icon: Option<String>,
    },
    /// Runtime 状态更新。
    RuntimeStatus(RuntimeStatus),
    /// 显示搜索面板（带有来自 Portal 的可选激活令牌）。
    ShowSearchPanel { activation_token: Option<String> },
    /// 显示面板并切到主页的指定页签。
    ///
    /// 与 [`Self::ShowSearchPanel`] 一样属于「让面板出现」的意图：外壳收到后
    /// 先确保窗口存在，再按 `tab` 切到主页视图。托盘菜单用它实现「主页」与
    /// 「设置」两个入口。
    ShowHome { tab: HomeTab },
    /// 隐藏搜索面板。
    HideSearchPanel,
    /// 宿主已打开一个（可能由 Surface 导航触发的）Surface。
    SurfaceOpened {
        /// 触发本次打开的上一个 Surface；None 表示搜索面板直接打开。
        from_session_id: Option<SurfaceSessionId>,
        /// 本次打开的 Surface id。
        surface_id: String,
        /// 打开结果。
        open: SurfaceOpen,
    },
    /// 宿主确认返回上一级；UI 负责恢复上一帧内容。
    SurfaceBackRequested {
        /// 发起返回的当前 Surface 会话。
        from_session_id: SurfaceSessionId,
    },
    /// 主题设置发生变化（来自设置系统的变更通知），UI 应立即切换。
    ThemeChanged {
        /// 当前主题完整快照。
        theme: crate::theme::ThemeSnapshot,
    },
    /// 主题导入完成。
    ThemeImportResult {
        /// 是否导入成功。
        ok: bool,
        /// 给用户看的说明。
        message: String,
        /// 成功时新主题 id。
        theme_id: Option<String>,
    },
    /// 窗口控制按钮风格发生变化（来自设置系统的变更通知）。
    WindowControlsChanged {
        /// 新的按钮风格。
        style: WindowControlStyle,
    },
    /// 结果条数上限设置发生变化（`core.search.result_limit`）。
    ResultLimitChanged {
        /// 新的上限（已保证 >= 1）。
        limit: usize,
    },
    /// 主页快照响应。
    HomeSnapshot {
        /// 对应的请求序号。
        request_id: u64,
        /// 聚合结果。
        snapshot: HomeSnapshot,
    },
    /// 主页快照聚合失败。
    HomeSnapshotFailed {
        /// 对应的请求序号。
        request_id: u64,
        /// 用户可读的失败原因。
        message: String,
    },
    /// 某个命名空间的设置发生变化，外壳应按需重拉主页快照。
    SettingsChanged {
        /// 命名空间字符串（`core` 或插件 id）。
        namespace: String,
    },
    /// 「显示最近使用」开关变化（`core.search.show_recent`）。
    ShowRecentChanged {
        /// 是否在搜索框下方显示最近使用一行。
        enabled: bool,
    },
    /// 自动粘贴窗口变化（`core.search.autopaste_secs`）。
    AutoPasteChanged {
        /// 新的窗口时长；`Duration::ZERO` 表示关闭（完全不读剪贴板）。
        window: Duration,
    },
    /// 自动清空窗口变化（`core.search.autoclear_minutes`）。
    AutoClearChanged {
        /// 新的窗口时长；`Duration::ZERO` 表示永不自动清空。
        window: Duration,
    },
    /// 最近使用一行（由宿主推送，外壳只负责渲染）。
    RecentUsed {
        /// 最多 10 条，按使用时间降序。
        items: Vec<RecentEntry>,
    },
}

// ─── Runtime 状态 ──────────────────────────────────────────────────────────

/// Runtime 的诊断状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeStatus {
    Running,
    Degraded { reason: String },
    Failed { reason: String },
}

#[cfg(test)]
mod window_control_style_tests {
    use super::*;

    #[test]
    fn window_control_style_round_trips_all_values() {
        for style in [
            WindowControlStyle::Auto,
            WindowControlStyle::Gpui,
            WindowControlStyle::Adwaita,
            WindowControlStyle::Breeze,
            WindowControlStyle::Materia,
            WindowControlStyle::OsxArc,
            WindowControlStyle::Vimix,
            WindowControlStyle::WhiteSur,
            WindowControlStyle::Windwood,
        ] {
            assert_eq!(WindowControlStyle::parse(style.as_str()), Some(style));
        }
    }

    #[test]
    fn window_control_style_rejects_unknown_value() {
        assert_eq!(WindowControlStyle::parse("nope"), None);
    }

    #[test]
    fn window_control_style_default_is_auto() {
        assert_eq!(WindowControlStyle::default(), WindowControlStyle::Auto);
        assert_eq!(
            WindowControlStyle::setting_variants(),
            vec![
                "auto".to_string(),
                "gpui".to_string(),
                "adwaita".to_string(),
                "breeze".to_string(),
                "materia".to_string(),
                "osx-arc".to_string(),
                "vimix".to_string(),
                "whitesur".to_string(),
                "windwood".to_string(),
            ]
        );
    }
}
