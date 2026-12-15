//! UI ↔ Host 通信协议。

use flick_plugin::action::ActionOutcome;
use crate::execution::Entry;
use crate::home::{HomeSnapshot, HomeTab, RecentEntry};
use flick_plugin::invocation::SurfaceOpen;
use flick_plugin::id::{InvocationId, QueryGeneration, SurfaceSessionId};
use crate::input::SearchInputSnapshot;
use crate::search::SearchResult;
use flick_plugin::settings::{SettingKey, SettingValue};
use flick_plugin::SurfaceEvent;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// 主题模式，取值与设置系统 `core.theme.mode` 一致。
///
/// 定义在协议层而不是某个外壳里：主题需要经 IPC 在宿主与 UI 之间同步
/// （`HostToUi::ThemeChanged` / `UiToHost::SetTheme`）。
pub use flick_plugin::style::ThemeMode;

pub use flick_plugin::style::WindowControlStyle;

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
    /// 用户执行一条结果条目（统一入口）。
    ///
    /// 普通 Action、SearchProvider 结果、主页「最近使用」重执行**全部**走这条
    /// 消息——它们是同一件事：[`Entry`] 的一次 Action 调用，区别仅在 `entry`
    /// 携带的 `item_id`（实例身份）与 `display`（展示快照）。
    ///
    /// # 往返路径
    ///
    /// 1. UI 发出本消息；
    /// 2. 协调器按 `generation` 校验（面板结果带代次，旧代次丢弃；主页/最近使用
    ///    无代次，传 [`None`]）；
    /// 3. 协调器调用 `ActionRuntime::invoke`，把 `entry` 转成一次 `ActionRequest`；
    /// 4. 产出使用记录时：`item_id` 非空按 `(action_id, item_id)` 记，`display`
    ///    作为展示覆盖；否则按 `action_id` 记，展示由 catalog 回查。
    Invoke {
        /// 该候选所属的查询代次；主页/最近使用入口无代次时为 `None`。
        generation: Option<QueryGeneration>,
        /// 结果行的稳定标识，仅用于候选身份校验；主页入口可为空串。
        result_id: String,
        /// 本次调用标识。
        invocation_id: InvocationId,
        /// 要执行的条目。
        entry: Entry,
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
    /// 插件自绘视图发出的 Surface 事件：关窗、导航、返回、改尺寸、通知。
    ///
    /// 这五个变体是**插件侧唯一需要跨进程的那一小撮**，因此定义在契约层
    /// （`flick_plugin::SurfaceEvent`），插件进程不必为了发一条关窗消息去依赖
    /// 整个宿主消息模型。宿主侧把它收拢成一个变体，匹配处多一层转发即可。
    Surface(SurfaceEvent),
    /// 打开一个 Surface（无来源会话），供设置页「打开设置界面」等入口使用。
    ///
    /// 与 [`UiToHost::SurfaceNavigate`] 的区别：本消息没有来源 Surface 会话，
    /// 是顶层打开。宿主按 `(plugin_id, surface_id)` 解析并回送
    /// [`HostToUi::SurfaceOpened`]（`from_session_id` 为 `None`）。
    OpenSurface {
        /// 目标 Surface 所属插件 id。
        plugin_id: String,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 参数。
        params: std::collections::BTreeMap<String, String>,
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
    /// 一次动作跑到一半，插件推来了一块增量。
    ///
    /// 与 [`Self::InvocationCompleted`] 同一个调用生命周期：收尾的那条仍然只
    /// 在完成时发一次，这里发的是**过程中**的旁白（进度、边查边出的结果）。
    /// 外壳拿它把「正在执行…」换成真的进展，而不是干等。
    ///
    /// `stream` 是宿主派给这次动作的流序号（就是宿主调用的 `seq`）。一次调用
    /// 只对应一个号，完成后这条流就结束，外壳不必自己记终态。
    ActionProgress {
        /// 流序号。
        stream: u64,
        /// 这块增量。
        update: flick_plugin::ActionUpdate,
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
    /// 插件请宿主在**它自己的**两个 Surface 之间切换（`HostCall::SelfSurface`）。
    ///
    /// 与 [`Self::SurfaceOpened`] 分开是因为发起方不同：那个是协调器走完导航
    /// 或调用后自己发的，这个还要先让守护进程去运行时开新会话、收旧会话。
    SelfSurfaceRequested {
        /// 发起请求的 Surface 会话；宿主据此找到插件与来源 Surface。
        session_id: SurfaceSessionId,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 的参数。
        params: std::collections::BTreeMap<String, String>,
    },
    /// 进程外插件请求改变自己的窗口尺寸；UI 去改对应那扇窗。
    ///
    /// 进程内插件的视图片就活在外壳里，改窗口是它自己的事，不会经过这条消息。
    SurfaceResized {
        /// 发起请求的 Surface 会话。
        session_id: SurfaceSessionId,
        /// 请求的宽高（内容区）；`None` 表示沿用当前值。
        size: Option<(f32, f32)>,
    },
    /// 主题设置发生变化（来自设置系统的变更通知），UI 应立即切换。
    ThemeChanged {
        /// 当前主题完整快照。
        theme: flick_plugin::theme::ThemeSnapshot,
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
