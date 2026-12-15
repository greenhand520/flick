//! 面板与外壳间的协议类型：入站事件与出站命令。

use flick_domain::*;

/// [`super::PanelState`] 接受的事件。
#[derive(Debug, Clone)]
pub enum PanelEvent {
    Show {
        activation_token: Option<String>,
    },
    Hide,
    InputChanged(String),
    /// UI 采集到完整输入快照（含文件/图片附件）。
    InputCaptured(SearchInputSnapshot),
    /// 针对某个输入 revision 的 UI 端防抖计时器已到期。
    DebounceFlush {
        revision: u64,
    },
    Submitted,
    EscapePressed,
    /// 退出当前 Surface，回到搜索框（面板保持可见）。
    SurfaceBack,
    /// 退出搜索模式（补参结束或用户主动取消），回到全局搜索。
    ExitSearchMode,
    SelectionUp,
    SelectionDown,
    WindowClosed,
    Routes {
        generation: QueryGeneration,
        items: Vec<SearchResult>,
    },
    /// 搜索阶段执行项（对应 [`HostToUi::ExecutionResults`]）。
    ExecutionResults {
        /// 产生这批执行项的查询代次。
        generation: QueryGeneration,
        /// 执行项。
        items: Vec<SearchResult>,
    },
    InvocationCompleted {
        invocation_id: InvocationId,
        outcome: ActionOutcome,
        /// 目标 Action 所属插件的注册图标（内联 SVG 或路径原始串）。
        plugin_icon: Option<String>,
    },
    /// 正在跑的调用推来了一块增量（对应 [`HostToUi::ActionProgress`]）。
    ///
    /// 面板一次只跑一个调用，所以不按 `stream` 分桶：谁在跑就归谁。真要同时
    /// 跑多个，这条事件得先带上调用 id，面板才分得清该往哪行贴。
    ActionProgress {
        /// 宿主派给这次动作的流序号。
        stream: u64,
        /// 这块增量。
        update: ActionUpdate,
    },
    /// 守护进程运行状态变化（停机中/恢复）。
    RuntimeStatus(RuntimeStatus),
}

/// [`super::PanelState`] 发出的出站命令。
#[derive(Debug, Clone, PartialEq)]
pub enum PanelAction {
    SendToHost(UiToHost),
    StartDebounce { revision: u64 },
}
