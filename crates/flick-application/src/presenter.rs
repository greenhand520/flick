//! 搜索面板状态机（presenter）。
//!
//! 本模块持有逻辑面板状态，与原生 UI 窗口无关，也不依赖任何 GUI 框架
//! （只用 `flick-domain` 的协议类型）。各 UI 外壳（gpui / iced 等）应直接复用
//! 这里的 `PanelState`/`PanelEvent`/`PanelAction`，从而做到「面板交互逻辑只有一份、
//! 且能在无 GUI 下单元测试」。
//!
//! 关闭原生窗口会隐藏面板，但会在一段短暂且有界的恢复期内
//! 保留其逻辑会话。

use flick_domain::*;
use std::time::{Duration, Instant};

use flick_search::merge_execution_results;

/// 结果区默认展示条数上限（与核心设置 `search.result_limit` 的声明默认值一致）。
///
/// 外壳启动时会用 [`PanelState::set_result_limit`] 覆盖为设置系统中的实际值。
pub const DEFAULT_RESULT_LIMIT: usize = 16;

/// [`PanelState`] 接受的事件。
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
    /// 搜索已落定（对应 [`HostToUi::SearchSettled`]）：本代次不会再补发结果。
    SearchSettled {
        /// 已落定的查询代次。
        generation: QueryGeneration,
    },
    InvocationCompleted {
        invocation_id: InvocationId,
        outcome: ActionOutcome,
        /// 目标 Action 所属插件的注册图标（内联 SVG 或路径原始串）。
        plugin_icon: Option<String>,
    },
    /// 守护进程运行状态变化（停机中/恢复）。
    RuntimeStatus(RuntimeStatus),
}

/// [`PanelState`] 发出的出站命令。
#[derive(Debug, Clone, PartialEq)]
pub enum PanelAction {
    SendToHost(UiToHost),
    StartDebounce { revision: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionState {
    pub index: usize,
    pub total: usize,
}

impl SelectionState {
    pub fn new() -> Self {
        Self { index: 0, total: 0 }
    }

    pub fn set_total(&mut self, total: usize) {
        self.total = total;
        if total == 0 {
            self.index = 0;
        } else if self.index >= total {
            self.index = total - 1;
        }
    }

    pub fn move_up(&mut self) {
        if self.total > 0 && self.index > 0 {
            self.index -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.total > 0 && self.index + 1 < self.total {
            self.index += 1;
        }
    }

    pub fn selected<'a>(&self, routes: &'a [SearchResult]) -> Option<&'a SearchResult> {
        (self.total > 0).then(|| routes.get(self.index)).flatten()
    }
}

impl Default for SelectionState {
    fn default() -> Self {
        Self::new()
    }
}

/// 进入 Surface 前的面板快照，用于退出时恢复。
#[derive(Debug, Clone)]
struct SurfaceReturn {
    /// 搜索文本。
    query: String,
    /// 待查询文本（兼容字段）。
    pending_query: String,
    /// 完整输入快照（文本/文件/图片）。
    input: SearchInputSnapshot,
    /// 结果列表。
    routes: Vec<SearchResult>,
    /// 选中下标。
    selection_index: usize,
    /// 查询代次。
    generation: QueryGeneration,
}

/// 一次搜索面板会话的逻辑状态。
#[derive(Debug)]
pub struct PanelState {
    pub visible: bool,
    pub created: bool,
    /// 实时的、受控文本输入值。
    pub query: String,
    /// 最近一次 UI 采集到的完整输入快照（文本/文件/图片）。
    pub input: SearchInputSnapshot,
    /// Phase 0 期间保留的兼容性字段；始终镜像 [`Self::query`]。
    pub pending_query: String,
    pub generation: QueryGeneration,
    pub routes: Vec<SearchResult>,
    pub selection: SelectionState,
    pub active_invocation: Option<InvocationId>,
    pub last_outcome: Option<ActionOutcome>,
    /// 当前打开的 Surface（若在 Surface 会话中）。非 Surface 结果仍放 `last_outcome`。
    opened_surface: Option<SurfaceOpen>,
    pub runtime_status: RuntimeStatus,
    pub activation_token: Option<String>,
    pub activation_token_applied: bool,
    /// 当前打开的 Surface 会话（若有）。
    surface_session: Option<SurfaceSessionId>,
    /// Surface 是否处于「搜索模式」（输入变化只触发 SearchChanged，不清结果）。
    surface_search: bool,
    debounce_revision: u64,
    flushed_debounce_revision: Option<u64>,
    hidden_at: Option<Instant>,
    /// 最近一次进入 Surface 的时刻（用于 autoclear 判定）。
    surface_entered_at: Option<Instant>,
    /// 进入 Surface 前的搜索快照，退出时按 autoclear 决定是否恢复。
    pre_surface: Option<SurfaceReturn>,
    /// 结果区一次展示的最大条数（来自核心设置 `search.result_limit`）。
    result_limit: usize,
    /// 面板隐藏多久后自动清空输入；`Duration::ZERO` 表示永不自动清空。
    autoclear: Duration,
    /// 面板搜索模式：动作缺参时进入，输入只补参不再触发全局查询。
    search_mode: Option<SearchModeState>,
    /// 最近一次发起调用的目标（缺参重提时用来重建目标并保留既有字段）。
    last_invoke_target: Option<InvocationTarget>,
}

/// 面板搜索模式状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchModeState {
    /// 补齐参数后要调用的目标。
    pub target: InvocationTarget,
    /// 需要填写的字段名。
    pub field: String,
    /// 作用域标签（输入框左侧提示）。
    pub label: String,
    /// 输入框占位符。
    pub placeholder: String,
    /// 进入时预填文本。
    pub prefill: String,
    /// 作用域插件图标（内联 SVG 或路径原始串）；为空时面板只显示 `label` 文字。
    pub plugin_icon: Option<String>,
}

impl PanelState {
    pub fn new() -> Self {
        Self {
            visible: false,
            created: false,
            query: String::new(),
            input: SearchInputSnapshot::text(String::new(), InputSource::Manual),
            pending_query: String::new(),
            generation: QueryGeneration::INITIAL,
            routes: Vec::new(),
            selection: SelectionState::new(),
            active_invocation: None,
            last_outcome: None,
            opened_surface: None,
            runtime_status: RuntimeStatus::Running,
            activation_token: None,
            activation_token_applied: false,
            surface_session: None,
            surface_search: false,
            debounce_revision: 0,
            flushed_debounce_revision: None,
            hidden_at: None,
            surface_entered_at: None,
            pre_surface: None,
            result_limit: DEFAULT_RESULT_LIMIT,
            autoclear: Duration::ZERO,
            search_mode: None,
            last_invoke_target: None,
        }
    }

    /// 设置结果区一次展示的最大条数（0 视为 1，避免清空结果区后无法恢复）。
    pub fn set_result_limit(&mut self, limit: usize) {
        self.result_limit = limit.max(1);
    }

    /// 当前生效的结果条数上限。
    pub fn result_limit(&self) -> usize {
        self.result_limit
    }

    /// 设置自动清空窗口。
    pub fn set_autoclear(&mut self, window: Duration) {
        self.autoclear = window;
    }

    /// 当前自动清空窗口。
    pub fn autoclear(&self) -> Duration {
        self.autoclear
    }

    /// 当前的输入防抖 revision，供 UI 任务接线和测试使用。
    pub fn debounce_revision(&self) -> u64 {
        self.debounce_revision
    }

    /// 当前打开的 Surface 会话（若有）。
    /// 进入一个 Surface 会话；`needs_search` 决定是否显示宿主搜索框。
    pub fn enter_surface(&mut self, session_id: SurfaceSessionId, needs_search: bool) {
        self.surface_session = Some(session_id);
        self.surface_search = needs_search;
    }

    /// 进入一个已打开的 Surface 会话（首开与导航共用）。
    ///
    /// 除写入 `opened_surface` / `surface_session` / 清空 `active_invocation` 外，
    /// 还要**接管**原 `on_invocation_completed` 里 `OpenSurface` 分支的全部逻辑：
    /// 记录 `surface_entered_at`、按 `needs_search` 保存 `pre_surface` 快照，
    /// 以及在 `needs_search == false` 时清空 query/routes、推进代次、作废防抖。
    pub fn restore_surface(
        &mut self,
        open: SurfaceOpen,
        query: String,
        surface_search: bool,
        now: Instant,
    ) {
        let needs_search = open.needs_search;
        self.query = query;
        self.pending_query.clone_from(&self.query);
        self.input = SearchInputSnapshot::text(self.query.clone(), InputSource::Manual);
        self.opened_surface = Some(open);
        self.surface_session = self.opened_surface.as_ref().map(|o| o.session_id);
        self.surface_search = surface_search;
        self.surface_entered_at = Some(now);
        self.pre_surface = if needs_search {
            None
        } else {
            Some(SurfaceReturn {
                query: self.query.clone(),
                pending_query: self.pending_query.clone(),
                input: self.input.clone(),
                routes: self.routes.clone(),
                selection_index: self.selection.index,
                generation: self.generation,
            })
        };
        if !needs_search {
            self.query.clear();
            self.pending_query.clear();
            self.input = SearchInputSnapshot::text(String::new(), InputSource::Manual);
            self.routes.clear();
            self.selection.set_total(0);
            self.generation = self.generation.next();
            self.debounce_revision = self.debounce_revision.wrapping_add(1);
            self.flushed_debounce_revision = None;
        }
        self.active_invocation = None;
    }

    /// 当前打开的 Surface（若在 Surface 会话中）。
    pub fn opened_surface(&self) -> Option<&SurfaceOpen> {
        self.opened_surface.as_ref()
    }

    /// 当前 outcome 对应的 Surface id；没有时为 None。
    pub fn last_outcome_surface_id(&self) -> Option<String> {
        self.opened_surface.as_ref().map(|o| o.surface_id.clone())
    }

    pub fn surface_session(&self) -> Option<SurfaceSessionId> {
        self.surface_session
    }

    /// Surface 是否处于搜索模式。
    pub fn surface_search(&self) -> bool {
        self.surface_search
    }

    /// 使用当前单调时间应用一个事件。
    ///
    /// 生产环境中的调用方通常使用此方法。[`Self::update_at`] 让
    /// 会话过期边界在测试和嵌入代码中保持确定性。
    pub fn update(&mut self, event: PanelEvent) -> Vec<PanelAction> {
        self.update_at(event, Instant::now())
    }

    /// 在调用方提供的单调时间戳处应用一个事件。
    pub fn update_at(&mut self, event: PanelEvent, now: Instant) -> Vec<PanelAction> {
        match event {
            PanelEvent::Show { activation_token } => self.on_show(activation_token, now),
            PanelEvent::Hide | PanelEvent::WindowClosed => self.on_hide(now),
            PanelEvent::EscapePressed => self.on_escape(now),
            PanelEvent::SurfaceBack => self.on_exit_surface(now),
            PanelEvent::ExitSearchMode => {
                self.exit_search_mode();
                vec![]
            }
            PanelEvent::InputChanged(text) => self.on_input_changed(text),
            PanelEvent::InputCaptured(snapshot) => self.on_input_captured(snapshot),
            PanelEvent::DebounceFlush { revision } => self.on_debounce_flush(revision),
            PanelEvent::Submitted => self.on_submitted(),
            PanelEvent::SelectionUp => {
                self.selection.move_up();
                vec![]
            }
            PanelEvent::SelectionDown => {
                self.selection.move_down();
                vec![]
            }
            PanelEvent::Routes { generation, items } => self.on_routes(generation, items),
            PanelEvent::ExecutionResults { generation, items } => {
                self.on_execution_results(generation, items)
            }
            PanelEvent::SearchSettled { generation } => self.on_search_settled(generation),
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome,
                plugin_icon,
            } => self.on_invocation_completed(invocation_id, outcome, plugin_icon, now),
            PanelEvent::RuntimeStatus(status) => {
                self.runtime_status = status;
                vec![]
            }
        }
    }

    /// 当前搜索模式（缺参补参会话）；外壳据此在输入框左侧渲染作用域提示。
    pub fn search_mode(&self) -> Option<&SearchModeState> {
        self.search_mode.as_ref()
    }

    /// 退出搜索模式并清空补参输入，回到普通搜索。
    pub fn exit_search_mode(&mut self) -> bool {
        if self.search_mode.take().is_none() {
            return false;
        }
        self.query.clear();
        self.input = SearchInputSnapshot::text(String::new(), InputSource::Manual);
        self.pending_query.clear();
        self.last_outcome = None;
        true
    }

    fn on_show(&mut self, activation_token: Option<String>, now: Instant) -> Vec<PanelAction> {
        let was_visible = self.visible;
        // 面板重开（含会话过期复位）会丢弃上一会话的在途调用，先请求取消。
        let mut pending = if was_visible {
            Vec::new()
        } else {
            self.cancel_active_invocation()
        };
        // 惰性判定：隐藏超过窗口才复位，不依赖任何定时器。
        if self.hidden_at.is_some_and(|hidden| {
            !self.autoclear.is_zero() && now.saturating_duration_since(hidden) >= self.autoclear
        }) {
            self.reset_expired_session();
        }

        self.created = true;
        self.visible = true;
        self.hidden_at = None;
        self.activation_token = activation_token;
        self.activation_token_applied = false;

        // 面板重新显示（含 resume 窗口内的快速重开）视为新会话：推进代次、
        // 清空上一会话遗留的候选与选择，并按当前输入重建，避免激活已失效的行。
        if !was_visible {
            self.generation = self.generation.next();
            self.routes.clear();
            self.selection.set_total(0);
            self.last_outcome = None;
            self.opened_surface = None;
            // 原生 Surface 的搜索交互由外壳直接调用原生视图回调，不经过 presenter。
            if self.surface_search {
                return pending;
            }
            if !self.input.text.is_empty()
                || !self.input.files.is_empty()
                || self.input.image.is_some()
            {
                pending.push(PanelAction::SendToHost(UiToHost::QueryChanged {
                    generation: self.generation,
                    input: self.input.clone(),
                }));
            }
            return pending;
        }

        // 已可见（例如重复 Show）：沿用当前结果，等新批次到达后替换。
        pending
    }

    /// 取走进行中的调用并生成一条 `Cancel`；没有进行中的调用时返回空。
    ///
    /// 取消是协作式的：这里只发出请求，不等待运行时回应。被取消的调用之后会
    /// 以 `ActionError::Cancelled` 收尾，那时 `active_invocation` 已被清空，
    /// `on_invocation_completed` 的守卫会丢弃该结果，因此不会弹出错误提示。
    fn cancel_active_invocation(&mut self) -> Vec<PanelAction> {
        match self.active_invocation.take() {
            Some(invocation_id) => {
                vec![PanelAction::SendToHost(UiToHost::Cancel { invocation_id })]
            }
            None => Vec::new(),
        }
    }

    fn on_hide(&mut self, now: Instant) -> Vec<PanelAction> {
        // 焦点丢失之后可能紧接着合成器的关闭请求。
        // 第一个事件负责该状态转换，并且只向宿主报告一次关闭。
        if !self.visible {
            return vec![];
        }

        // 面板关闭后旧调用的结果不再有人接收，先请求取消。
        let mut actions = self.cancel_active_invocation();
        self.visible = false;
        self.hidden_at = Some(now);
        // 尚未完成的 UI 防抖任务无法取消。使它们的 revision
        // 失效可让任何迟到的完成操作变得无害。
        self.debounce_revision = self.debounce_revision.wrapping_add(1);
        self.flushed_debounce_revision = None;

        actions.push(PanelAction::SendToHost(UiToHost::SearchPanelClosed));
        // Surface 会话随面板隐藏而关闭；清空本地会话状态。
        if let Some(session) = self.surface_session.take() {
            self.surface_search = false;
            actions.push(PanelAction::SendToHost(UiToHost::SurfaceClosed {
                session_id: session,
            }));
        }
        self.surface_entered_at = None;
        self.pre_surface = None;
        actions
    }

    /// Esc：清空查询与附件，然后按隐藏处理。
    ///
    /// 与 `Hide` 的区别在于 Esc 是「用户主动放弃本次搜索」，
    /// 因此要同时清空输入与结果区（设计文档 §6：整批替换，不保留旧结果）。
    fn on_escape(&mut self, now: Instant) -> Vec<PanelAction> {
        if !self.visible {
            return vec![];
        }
        self.query.clear();
        self.input = SearchInputSnapshot::text(String::new(), InputSource::Manual);
        self.pending_query.clear();
        self.routes.clear();
        self.selection.set_total(0);
        self.search_mode = None;
        self.on_hide(now)
    }

    /// 退出当前 Surface 回到搜索框；面板保持可见。
    ///
    /// - `needs_search=true` 的 Surface：保留当前输入与结果。
    /// - `needs_search=false` 的 Surface：未超过 `autoclear` 窗口则恢复进入前快照，
    ///   超过则清空输入与结果（与 Esc 的「放弃搜索」语义一致）。
    fn on_exit_surface(&mut self, now: Instant) -> Vec<PanelAction> {
        let Some(session) = self.surface_session.take() else {
            return vec![];
        };
        let had_search = self.surface_search;
        self.surface_search = false;
        let entered_at = self.surface_entered_at.take();
        self.opened_surface = None;
        let actions = vec![PanelAction::SendToHost(UiToHost::SurfaceClosed {
            session_id: session,
        })];

        if had_search {
            return actions;
        }
        let expired = match entered_at {
            Some(entered) => {
                !self.autoclear.is_zero()
                    && now.saturating_duration_since(entered) >= self.autoclear
            }
            None => false,
        };
        if expired {
            self.pre_surface = None;
            self.query.clear();
            self.pending_query.clear();
            self.input = SearchInputSnapshot::text(String::new(), InputSource::Manual);
            self.routes.clear();
            self.selection.set_total(0);
            self.generation = self.generation.next();
            self.debounce_revision = self.debounce_revision.wrapping_add(1);
            self.flushed_debounce_revision = None;
        } else if let Some(saved) = self.pre_surface.take() {
            self.query = saved.query;
            self.pending_query = saved.pending_query;
            self.input = saved.input;
            self.routes = saved.routes;
            self.generation = saved.generation;
            self.selection = SelectionState {
                index: saved
                    .selection_index
                    .min(self.routes.len().saturating_sub(1)),
                total: self.routes.len(),
            };
        }
        actions
    }

    fn on_input_changed(&mut self, text: String) -> Vec<PanelAction> {
        // `query` 是受控的 UI TextInput 值。它必须在与用户输入
        // 同一个事件轮次中更新，这样光标编辑和长时间按住 Backspace
        // 重复输入都不会观察到过期的模型文本。
        self.query = text;
        // 手动键入始终回到纯文本输入：立即清空此前的文件/图片附件，
        // 并切换 `source: Manual`。不因为文本看起来像路径/URL 而变成 Files。
        self.input = SearchInputSnapshot::text(self.query.clone(), InputSource::Manual);
        self.pending_query.clone_from(&self.query);
        self.debounce_revision = self.debounce_revision.wrapping_add(1);
        self.flushed_debounce_revision = None;

        // Surface 搜索模式：结果面板仍由 Surface 会话持有，
        // 因此输入变化只更新查询并重新防抖，绝不清空结果。
        if self.surface_search {
            return vec![PanelAction::StartDebounce {
                revision: self.debounce_revision,
            }];
        }

        // QueryGeneration 用于防范异步的运行时结果；上方的本地 revision
        // 则独立地防范 UI 防抖任务。
        self.generation = self.generation.next();
        // 新一次查询的结果会整批替换旧结果（不再跨批次累积），
        // 因此这里保留旧行避免输入过程中结果区闪烁，等新批次到达后覆盖。
        self.last_outcome = None;
        self.opened_surface = None;
        // 新查询取代旧调用：先请求取消，再清空本地跟踪。
        let mut actions = self.cancel_active_invocation();
        actions.push(PanelAction::StartDebounce {
            revision: self.debounce_revision,
        });
        actions
    }

    /// 应用一次完整输入快照：文件/图片输入也能推进查询代次并触发防抖。
    fn on_input_captured(&mut self, snapshot: SearchInputSnapshot) -> Vec<PanelAction> {
        self.query = snapshot.text.clone();
        self.pending_query.clone_from(&self.query);
        self.input = snapshot;
        self.debounce_revision = self.debounce_revision.wrapping_add(1);
        self.flushed_debounce_revision = None;

        if self.surface_search {
            return vec![PanelAction::StartDebounce {
                revision: self.debounce_revision,
            }];
        }

        self.generation = self.generation.next();
        // 非手动输入（粘贴/拖拽/图片）没有文本防抖的中间态，直接清空旧结果，
        // 避免附件结果与上一次文本查询的结果混在一起。
        if self.input.source != InputSource::Manual {
            self.routes.clear();
            self.selection.set_total(0);
        }
        self.last_outcome = None;
        self.opened_surface = None;
        // 新输入取代旧调用：先请求取消，再清空本地跟踪。
        let mut actions = self.cancel_active_invocation();
        actions.push(PanelAction::StartDebounce {
            revision: self.debounce_revision,
        });
        actions
    }

    fn on_debounce_flush(&mut self, revision: u64) -> Vec<PanelAction> {
        if revision != self.debounce_revision
            || self.flushed_debounce_revision == Some(revision)
            || !self.visible
        {
            return vec![];
        }

        self.flushed_debounce_revision = Some(revision);

        // 搜索模式只收集补参文本，不触发全局查询。
        if self.search_mode.is_some() {
            return vec![];
        }

        // 原生 Surface 的搜索交互由外壳直接调用原生视图回调，不经过 presenter。
        if self.surface_search {
            return vec![];
        }

        vec![PanelAction::SendToHost(UiToHost::QueryChanged {
            generation: self.generation,
            input: self.input.clone(),
        })]
    }

    fn on_submitted(&mut self) -> Vec<PanelAction> {
        if let Some(mode) = self.search_mode.clone() {
            let invocation_id = InvocationId::new();
            self.active_invocation = Some(invocation_id);
            let text = self.query.trim().to_string();
            let target = match &mode.target {
                InvocationTarget::Action { action_id, input } => {
                    let mut input = input.clone();
                    input.text = text;
                    InvocationTarget::action_with_input(action_id.clone(), input)
                }
                other => other.clone(),
            };
            return vec![PanelAction::SendToHost(UiToHost::Invoke {
                generation: self.generation,
                result_id: format!("needs-input:{}", mode.field),
                invocation_id,
                target,
            })];
        }
        // 原生 Surface 的搜索交互由外壳直接调用原生视图回调，不经过 presenter。
        if self.surface_search {
            return vec![];
        }

        let has_input =
            !self.query.is_empty() || !self.input.files.is_empty() || self.input.image.is_some();
        if !has_input || self.routes.is_empty() {
            return vec![];
        }
        let Some(result) = self.selection.selected(&self.routes).cloned() else {
            return vec![];
        };

        self.invoke_result(&result)
    }

    /// 触发当前选中的一条结果（点击 / 回车 / 落定自动执行共用）。
    ///
    /// 搜索阶段 Execution 项交给产出它的父 Action（`ExecutionActivated`）；
    /// 其余走统一调用协议：结果行自带目标，Action 目标以行自带 input 为基底，
    /// 只把 `text` 换成当前输入，保留行里声明的字段（如引擎/站点 id）。
    fn invoke_result(&mut self, result: &SearchResult) -> Vec<PanelAction> {
        // 搜索阶段 Execution 项不是独立 Action：交给产出它的父 Action 处理。
        if let Some(execution) = result.execution.as_ref() {
            let invocation_id = execution.invocation_id;
            self.active_invocation = Some(invocation_id);
            return vec![PanelAction::SendToHost(UiToHost::ExecutionActivated {
                generation: self.generation,
                parent_action_id: execution.parent_action_id.clone(),
                invocation_id,
                item_id: Some(execution.item_id.clone()),
                event: ExecutionEventKind::Activate,
            })];
        }

        let invocation_id = InvocationId::new();
        self.active_invocation = Some(invocation_id);
        let target = match &result.target {
            InvocationTarget::Action { action_id, input } => {
                let mut input = input.clone();
                let current = self.input.to_action_input();
                input.text = current.text;
                input.kind = current.kind;
                input.files = current.files;
                input.image = current.image;
                InvocationTarget::action_with_input(action_id.clone(), input)
            }
            other => other.clone(),
        };
        self.last_invoke_target = Some(target.clone());
        vec![PanelAction::SendToHost(UiToHost::Invoke {
            generation: self.generation,
            result_id: result.id.clone(),
            invocation_id,
            target,
        })]
    }

    fn on_routes(
        &mut self,
        generation: QueryGeneration,
        items: Vec<SearchResult>,
    ) -> Vec<PanelAction> {
        // 迟到/未来代次一律丢弃：`Routes` 不带查询文本，无法做
        // 「文本仍在链中」的判定，安全侧选择直接丢弃。
        if generation != self.generation {
            return vec![];
        }
        // 第二道闸：面板已隐藏（含 Escape）时丢弃迟到批次，避免写回孤儿候选。
        if !self.visible {
            return vec![];
        }
        // 替换语义：本批结果整体覆盖上一批，不做跨查询累积/去重。
        self.routes = items;
        self.apply_display_limit();
        self.selection.set_total(self.routes.len());
        vec![]
    }

    /// 按当前结果上限截断展示列表。
    fn apply_display_limit(&mut self) {
        if self.routes.len() > self.result_limit {
            self.routes.truncate(self.result_limit);
        }
    }

    /// 把搜索阶段执行项并入当前结果。
    ///
    /// 规则：代次不符丢弃；按 [`RouteItemKey`] 去重；插到父 Action 之后；
    /// 分数继承父项。具体合并语义见 [`crate::accumulate::merge_execution_batch`]。
    fn on_execution_results(
        &mut self,
        generation: QueryGeneration,
        items: Vec<SearchResult>,
    ) -> Vec<PanelAction> {
        if generation != self.generation {
            return vec![];
        }
        // 第二道闸：面板已隐藏（含 Escape）时丢弃同代次执行项，避免把孤儿
        // 子项写回 `self.routes` 并重新点亮结果区。
        if !self.visible {
            return vec![];
        }
        // 执行项属于同一代次，插到当前批次的父 Action 之后（不是跨查询累积）。
        merge_execution_results(&mut self.routes, items);
        self.apply_display_limit();
        self.selection.set_total(self.routes.len());
        vec![]
    }

    /// 搜索落定：结果已全部到齐。若整批结果恰好只有 1 条，替用户直接执行它
    /// （「唯一命中即执行」），多结果则保持列表交用户选择。
    ///
    /// 会抑制自动执行的场景：
    /// - 代次不符 / 面板不可见：丢弃（与 `on_routes` 同侧）。
    /// - 搜索模式（补参会话）或原生 Surface 搜索：这两类交互不由全局结果驱动。
    /// - 正在执行某个调用（`active_invocation` 已占用）：不抢占。
    /// - 结果数 != 1：交给用户。
    ///
    /// 可视反馈：`invoke_result` 会置 `active_invocation`，面板据此渲染「正在
    /// 执行…」，随后 `InvocationCompleted` 换成结果（文本/通知/错误/补参页），
    /// 失败与撤回路径与手动点击完全一致。
    fn on_search_settled(&mut self, generation: QueryGeneration) -> Vec<PanelAction> {
        if generation != self.generation || !self.visible {
            return vec![];
        }
        if self.search_mode.is_some() || self.surface_search {
            return vec![];
        }
        if self.active_invocation.is_some() {
            return vec![];
        }
        if self.routes.len() != 1 {
            return vec![];
        }
        // 图片/文件输入不自动执行：这类输入下用户往往还在挑选动作
        // （例如只有 OCR 被召回），自动跑一个需要额外语义的动作没有意义。
        if self.input.image.is_some() || !self.input.files.is_empty() {
            return vec![];
        }
        let result = self.routes[0].clone();
        // 只有产出该行的 Provider/Action 标注「这是关键词直接触发的强意图召回」
        // 时才替用户执行；常驻入口行（如常驻引擎、站点行）与普通动作默认不置位。
        if !result.auto_invoke {
            return vec![];
        }
        self.invoke_result(&result)
    }

    fn on_invocation_completed(
        &mut self,
        invocation_id: InvocationId,
        outcome: ActionOutcome,
        plugin_icon: Option<String>,
        _now: Instant,
    ) -> Vec<PanelAction> {
        // 调用可能在新查询或会话过期之后才完成。不要让它
        // 复活过期的结果界面。
        if self.active_invocation != Some(invocation_id) {
            return vec![];
        }

        self.active_invocation = None;

        // 动作缺参：进入面板搜索模式，预填文本并保留提示。
        if let ActionOutcome::NeedsInput {
            field,
            label,
            placeholder,
            prefill,
        } = &outcome
        {
            // 目标取自上次调用：结果行自带字段（引擎/站点 id）必须保留，
            // 否则重提时动作会把它当成「未选引擎」再次索要输入。
            let target = self
                .last_invoke_target
                .clone()
                .map(|target| match target {
                    InvocationTarget::Action { action_id, input } => {
                        let mut input = input;
                        input.text = prefill.clone();
                        InvocationTarget::action_with_input(action_id, input)
                    }
                    other => other,
                })
                .unwrap_or_else(|| {
                    InvocationTarget::action_with_input(
                        ActionId::from_static("unknown"),
                        ActionInput::plain_text(prefill.clone()),
                    )
                });
            self.search_mode = Some(SearchModeState {
                target,
                field: field.clone(),
                label: label.clone(),
                placeholder: placeholder.clone(),
                prefill: prefill.clone(),
                plugin_icon,
            });
            self.query.clone_from(prefill);
            self.pending_query.clone_from(prefill);
            self.input = SearchInputSnapshot::text(prefill.clone(), InputSource::Manual);
            self.last_outcome = Some(outcome);
            return vec![];
        }

        // 搜索模式下的调用成功完成：本次补参结束，退出搜索模式回到全局搜索。
        self.search_mode = None;

        // 运行时不再经 InvocationCompleted 返回 Surface（首开走 SurfaceOpened 通道），
        // 这里只需清掉可能残留的 Surface 会话标记。
        self.surface_session = None;
        self.surface_search = false;

        // `Notice` 由守护进程转成系统通知，面板不显示；若留在 `last_outcome`，
        // 布局会按「有结果」预留一行高度却渲染不出内容。
        if !matches!(outcome, ActionOutcome::Notice { .. }) {
            self.last_outcome = Some(outcome);
        }
        vec![]
    }

    fn reset_expired_session(&mut self) {
        self.query.clear();
        self.input = SearchInputSnapshot::text(String::new(), InputSource::Manual);
        self.pending_query.clear();
        self.debounce_revision = self.debounce_revision.wrapping_add(1);
        self.flushed_debounce_revision = None;
        self.routes.clear();
        self.selection.set_total(0);
        self.active_invocation = None;
        self.last_outcome = None;
        self.opened_surface = None;
        self.surface_session = None;
        self.surface_search = false;
        self.surface_entered_at = None;
        self.pre_surface = None;
    }
}

impl Default for PanelState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use flick_search::project_route_item;

    fn open_surface(session: SurfaceSessionId, needs_search: bool) -> SurfaceOpen {
        SurfaceOpen {
            surface_id: "surface".into(),
            session_id: session,
            needs_search,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            geometry: None,
        }
    }

    fn state_in_surface_search(session: SurfaceSessionId) -> PanelState {
        let mut st = PanelState::new();
        st.visible = true;
        st.active_invocation = Some(InvocationId::new());
        st.surface_session = Some(session);
        st.surface_search = true;
        st.opened_surface = Some(open_surface(session, true));
        st
    }

    #[test]
    fn surface_input_keeps_results_and_flush_is_noop() {
        let session = SurfaceSessionId::new();
        let mut st = state_in_surface_search(session);
        let before_active = st.active_invocation;

        let actions = st.update(PanelEvent::InputChanged("abc".into()));
        assert!(
            matches!(actions.as_slice(), [PanelAction::StartDebounce { .. }]),
            "surface input should start a debounce, got {actions:?}"
        );
        // 关键：Surface 搜索模式下输入变化绝不清空当前结果。
        assert!(
            st.opened_surface.is_some(),
            "surface input must not clear opened_surface"
        );
        assert_eq!(st.active_invocation, before_active);

        let revision = st.debounce_revision();
        let actions = st.update(PanelEvent::DebounceFlush { revision });
        // 原生 Surface 的搜索交互由外壳直接调用原生视图回调，presenter 不再转发。
        assert!(actions.is_empty(), "surface debounce flush should be a noop");
        assert!(st.surface_search());
    }

    #[test]
    fn surface_hide_emits_surface_closed_and_clears_state() {
        let session = SurfaceSessionId::new();
        let mut st = state_in_surface_search(session);

        let actions = st.update(PanelEvent::Hide);
        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::SurfaceClosed {
                session_id: session,
            }))
        );
        assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)));
        assert_eq!(st.surface_session(), None);
        assert!(!st.surface_search());
    }

    #[test]
    fn surface_submitted_is_noop_for_native_search() {
        let session = SurfaceSessionId::new();
        let mut st = state_in_surface_search(session);
        st.query = "hello".into();

        let actions = st.update(PanelEvent::Submitted);
        // 原生 Surface 的搜索提交由外壳直接调用原生视图回调，presenter 不再转发。
        assert!(actions.is_empty(), "surface submitted should be a noop");
        assert!(st.surface_search());
    }

    /// Execution 项按 Enter 必须发 `ExecutionActivated`，而不是把它当普通 Action Invoke。
    #[test]
    fn submitted_execution_item_emits_execution_activated() {
        let mut st = PanelState::new();
        st.visible = true;
        st.query = "fire".into();
        let parent = ActionId::from_static("flick.builtin.apps.search");
        let invocation_id = InvocationId::new();
        let item = ExecutionItem {
            item_id: "app:firefox".into(),
            parent_action_id: parent.clone(),
            invocation_id,
            title: "Firefox".into(),
            subtitle: Some("firefox".into()),
            icon: None,
            badge: None,
            output: Default::default(),
        };
        st.routes = vec![project_route_item(&RouteItem::execution(item, 0.0))];
        st.selection.set_total(1);

        let actions = st.update(PanelEvent::Submitted);
        assert_eq!(st.active_invocation, Some(invocation_id));
        match actions.as_slice() {
            [
                PanelAction::SendToHost(UiToHost::ExecutionActivated {
                    generation,
                    parent_action_id,
                    invocation_id: sent_invocation,
                    item_id,
                    event,
                }),
            ] => {
                assert_eq!(*generation, st.generation);
                assert_eq!(parent_action_id, &parent);
                assert_eq!(*sent_invocation, invocation_id);
                assert_eq!(item_id.as_deref(), Some("app:firefox"));
                assert_eq!(*event, ExecutionEventKind::Activate);
            }
            other => panic!("expected ExecutionActivated, got {other:?}"),
        }
    }

    #[test]
    fn restore_surface_records_session_and_search() {
        let session = SurfaceSessionId::new();
        let mut st = PanelState::new();
        st.visible = true;
        st.active_invocation = Some(InvocationId::new());

        st.restore_surface(
            open_surface(session, true),
            String::new(),
            true,
            Instant::now(),
        );
        assert_eq!(st.surface_session(), Some(session));
        assert!(st.surface_search());
        assert!(st.active_invocation.is_none());
    }

    #[test]
    fn surface_without_search_clears_query_and_routes() {
        let session = SurfaceSessionId::new();
        let mut st = PanelState::new();
        st.visible = true;
        st.query = "echo".into();
        st.pending_query = "echo".into();
        st.routes = vec![action_route("a.v1.one", "A", 1.0)];
        st.selection.set_total(1);
        let generation_before = st.generation;

        st.active_invocation = Some(InvocationId::new());
        st.restore_surface(
            open_surface(session, false),
            "echo".into(),
            false,
            Instant::now(),
        );

        assert_eq!(st.surface_session(), Some(session));
        assert!(
            !st.surface_search(),
            "needs_search=false 应标记为不显示搜索框"
        );
        assert!(st.query.is_empty(), "搜索框文本必须清空");
        assert!(st.pending_query.is_empty(), "待发查询必须清空");
        assert!(st.routes.is_empty(), "候选必须清空");
        assert_eq!(st.selection.total, 0, "选中态必须清空");
        assert_eq!(
            st.generation,
            generation_before.next(),
            "应推进代次作废旧查询"
        );
    }

    #[test]
    fn captured_file_snapshot_keeps_attachments_and_queries_host() {
        let mut state = PanelState::new();
        state.visible = true;
        let file = flick_domain::FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        let snapshot = SearchInputSnapshot::files(vec![file.clone()], InputSource::DragDrop);

        let actions = state.update_at(PanelEvent::InputCaptured(snapshot.clone()), Instant::now());
        assert_eq!(state.input, snapshot);
        assert_eq!(state.query, "file:///tmp/a.txt");
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, PanelAction::StartDebounce { .. }))
        );

        let sent = state.update_at(
            PanelEvent::DebounceFlush {
                revision: state.debounce_revision(),
            },
            Instant::now(),
        );
        assert!(sent.iter().any(|a| matches!(
            a,
            PanelAction::SendToHost(UiToHost::QueryChanged { input, .. })
                if input.files == vec![file.clone()]
        )));
    }

    #[test]
    fn manual_typing_updates_snapshot_text() {
        let mut state = PanelState::new();
        state.visible = true;
        state.update_at(PanelEvent::InputChanged("abc".into()), Instant::now());
        assert_eq!(state.input.kind, UiInputKind::Text);
        assert_eq!(state.input.text, "abc");
    }

    #[test]
    fn manual_typing_clears_attachment_and_switches_to_manual() {
        let mut state = PanelState::new();
        state.visible = true;
        let file = flick_domain::FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        state.update_at(
            PanelEvent::InputCaptured(SearchInputSnapshot::files(
                vec![file],
                InputSource::ClipboardRecent,
            )),
            Instant::now(),
        );
        assert!(!state.input.files.is_empty());

        state.update_at(PanelEvent::InputChanged("abc".into()), Instant::now());
        assert_eq!(state.input.kind, UiInputKind::Text);
        assert_eq!(state.input.source, InputSource::Manual);
        assert!(state.input.files.is_empty());
        assert!(state.input.image.is_none());
    }

    /// 构造一个普通 Action 候选。
    fn action_route(id: &'static str, title: &str, score: f64) -> SearchResult {
        project_route_item(&RouteItem::action(ActionId::from_static(id), title, score))
    }

    /// 同 `action_route`，但标记 `auto_invoke=true`（模拟「关键词直接命中」召回）。
    fn auto_route(id: &'static str, title: &str, score: f64) -> SearchResult {
        let mut r = action_route(id, title, score);
        r.auto_invoke = true;
        r
    }

    /// 构造某父 Action 下的一条执行项。
    fn execution_route(parent: &'static str, title: &str, score: f64) -> SearchResult {
        let item = ExecutionItem {
            item_id: format!("{parent}:{title}"),
            parent_action_id: ActionId::from_static(parent),
            invocation_id: InvocationId::new(),
            title: title.into(),
            subtitle: None,
            icon: None,
            badge: None,
            output: Default::default(),
        };
        project_route_item(&RouteItem::execution(item, score))
    }

    /// 让面板进入可见的手动输入状态。
    fn visible_manual_panel() -> PanelState {
        let mut st = PanelState::new();
        st.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            Instant::now(),
        );
        st
    }

    #[test]
    fn enter_surface_records_session_and_restore_restores_previous_outcome() {
        let mut st = visible_manual_panel();
        let first = SurfaceSessionId::new();
        st.enter_surface(first, true);
        assert_eq!(st.surface_session(), Some(first));
        assert!(st.surface_search());

        let open = SurfaceOpen {
            surface_id: "detail".into(),
            session_id: first,
            needs_search: true,
            plugin_id: Some("demo".into()),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            geometry: None,
        };
        st.restore_surface(open.clone(), "query".into(), true, Instant::now());
        assert_eq!(st.surface_session(), Some(first));
        assert_eq!(st.opened_surface, Some(open));
        assert_eq!(st.query, "query");
    }

    #[test]
    fn surface_back_restores_previous_results_before_autoclear() {
        let mut st = visible_manual_panel();
        st.query = "abc".into();
        st.pending_query = "abc".into();
        st.input = SearchInputSnapshot::text("abc".to_string(), InputSource::Manual);
        st.routes = vec![action_route("demo.one", "One", 1.0)];
        st.selection.set_total(1);
        st.set_autoclear(Duration::from_secs(600));
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);
        let session = SurfaceSessionId::new();

        st.restore_surface(
            open_surface(session, false),
            "abc".into(),
            false,
            Instant::now(),
        );
        assert!(st.routes.is_empty(), "进入插件页时搜索阶段结果应清空");

        let actions = st.update_at(PanelEvent::SurfaceBack, Instant::now());
        assert!(st.visible, "退出插件页不隐藏面板");
        assert_eq!(st.routes.len(), 1, "窗口期内应恢复进入前的结果");
        assert_eq!(st.query, "abc");
        assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SurfaceClosed {
            session_id: session,
        })));
        assert_eq!(st.surface_session(), None);
    }

    #[test]
    fn surface_back_clears_after_autoclear_expired() {
        let mut st = visible_manual_panel();
        st.routes = vec![action_route("demo.one", "One", 1.0)];
        st.selection.set_total(1);
        st.set_autoclear(Duration::from_millis(1));
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);
        let session = SurfaceSessionId::new();
        let entered = Instant::now();

        st.restore_surface(
            open_surface(session, false),
            String::new(),
            false,
            entered,
        );
        std::thread::sleep(Duration::from_millis(5));
        st.update_at(PanelEvent::SurfaceBack, Instant::now());

        assert!(st.routes.is_empty(), "超过 autoclear 窗口应保持清空");
        assert!(st.query.is_empty());
    }

    #[test]
    fn surface_back_keeps_input_for_surface_with_search() {
        let session = SurfaceSessionId::new();
        let mut st = state_in_surface_search(session);
        st.query = "kept".into();
        st.set_autoclear(Duration::from_millis(1));
        let actions = st.update_at(PanelEvent::SurfaceBack, Instant::now());
        assert_eq!(st.query, "kept", "needs_search=true 的 Surface 退出保留输入");
        assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SurfaceClosed {
            session_id: session,
        })));
    }

    /// 构造一个「面板可见且有进行中调用」的状态。
    fn panel_with_active_invocation() -> (PanelState, InvocationId) {
        let mut st = visible_manual_panel();
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);
        (st, invocation_id)
    }

    /// 输入变化使旧调用失效：先发 Cancel，再清空本地跟踪。
    #[test]
    fn input_change_cancels_active_invocation() {
        let (mut st, invocation_id) = panel_with_active_invocation();

        let actions = st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());

        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
            "expected Cancel, got {actions:?}"
        );
        assert_eq!(st.active_invocation, None);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, PanelAction::StartDebounce { .. })),
            "debounce must still start"
        );
    }

    /// 附件输入同样要取消旧调用。
    #[test]
    fn captured_input_cancels_active_invocation() {
        let (mut st, invocation_id) = panel_with_active_invocation();
        let file = FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };

        let actions = st.update_at(
            PanelEvent::InputCaptured(SearchInputSnapshot::files(vec![file], InputSource::DragDrop)),
            Instant::now(),
        );

        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
            "expected Cancel, got {actions:?}"
        );
        assert_eq!(st.active_invocation, None);
    }

    /// 隐藏面板时取消在途调用，同时照常上报关闭。
    #[test]
    fn hide_cancels_active_invocation() {
        let (mut st, invocation_id) = panel_with_active_invocation();

        let actions = st.update_at(PanelEvent::Hide, Instant::now());

        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
            "expected Cancel, got {actions:?}"
        );
        assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)));
        assert_eq!(st.active_invocation, None);
    }

    /// Esc 走同一条隐藏路径，也要取消。
    #[test]
    fn escape_cancels_active_invocation() {
        let (mut st, invocation_id) = panel_with_active_invocation();

        let actions = st.update_at(PanelEvent::EscapePressed, Instant::now());

        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
            "expected Cancel, got {actions:?}"
        );
        assert_eq!(st.active_invocation, None);
    }

    /// 面板重开视为新会话：上一会话的在途调用必须取消。
    #[test]
    fn reopen_cancels_active_invocation() {
        let (mut st, invocation_id) = panel_with_active_invocation();
        let now = Instant::now();
        st.update_at(PanelEvent::Hide, now);
        st.active_invocation = Some(invocation_id);

        let actions = st.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            now + Duration::from_secs(1),
        );

        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
            "expected Cancel on reopen, got {actions:?}"
        );
        assert_eq!(st.active_invocation, None);
    }

    /// 没有进行中的调用时不得凭空发 Cancel。
    #[test]
    fn no_cancel_without_active_invocation() {
        let mut st = visible_manual_panel();

        for event in [
            PanelEvent::InputChanged("ho".into()),
            PanelEvent::EscapePressed,
        ] {
            let actions = st.update_at(event, Instant::now());
            assert!(
                !actions
                    .iter()
                    .any(|a| matches!(a, PanelAction::SendToHost(UiToHost::Cancel { .. }))),
                "unexpected Cancel: {actions:?}"
            );
        }
    }

    /// 展示列表应被 `search.result_limit` 截断。
    #[test]
    fn hidden_panel_keeps_input_within_autoclear_window() {
        let mut st = visible_manual_panel();
        st.set_autoclear(Duration::from_secs(60));
        let base = Instant::now();
        st.update_at(PanelEvent::InputChanged("hello".into()), base);
        st.update_at(PanelEvent::Hide, base);
        st.update_at(
            PanelEvent::Show { activation_token: None },
            base + Duration::from_secs(30),
        );
        assert_eq!(st.query, "hello");
    }

    #[test]
    fn hidden_panel_resets_input_after_autoclear_window() {
        let mut st = visible_manual_panel();
        st.set_autoclear(Duration::from_secs(60));
        let base = Instant::now();
        st.update_at(PanelEvent::InputChanged("hello".into()), base);
        st.update_at(PanelEvent::Hide, base);
        st.update_at(
            PanelEvent::Show { activation_token: None },
            base + Duration::from_secs(90),
        );
        assert!(st.query.is_empty());
    }

    #[test]
    fn zero_autoclear_never_resets() {
        let mut st = visible_manual_panel();
        st.set_autoclear(Duration::ZERO);
        let base = Instant::now();
        st.update_at(PanelEvent::InputChanged("hello".into()), base);
        st.update_at(PanelEvent::Hide, base);
        st.update_at(
            PanelEvent::Show { activation_token: None },
            base + Duration::from_secs(86_400),
        );
        assert_eq!(st.query, "hello");
    }

    #[test]
    fn routes_are_truncated_to_result_limit() {
        let mut st = visible_manual_panel();
        st.set_result_limit(2);
        st.update_at(PanelEvent::InputChanged("ab".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: ["a.v1.i0", "a.v1.i1", "a.v1.i2", "a.v1.i3", "a.v1.i4"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, id)| action_route(id, &format!("Item{i}"), 5.0 - i as f64))
                    .collect(),
            },
            Instant::now(),
        );
        assert_eq!(st.routes.len(), 2, "展示列表必须截断到上限");
        assert_eq!(st.selection.total, 2, "选中范围必须与展示列表一致");
        assert!(st.selection.selected(&st.routes).is_some());
    }

    /// 执行项并入后同样受上限约束，且不会留下孤儿子项。
    #[test]
    fn execution_results_respect_result_limit() {
        let mut st = visible_manual_panel();
        st.set_result_limit(2);
        st.update_at(PanelEvent::InputChanged("ap".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.apps", "Apps", 9.0)],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::ExecutionResults {
                generation: st.generation,
                items: vec![
                    execution_route("a.v1.apps", "Firefox", 0.0),
                    execution_route("a.v1.apps", "Files", 0.0),
                ],
            },
            Instant::now(),
        );
        assert_eq!(st.routes.len(), 2);
        assert_eq!(
            st.routes[0].target.action_id(),
            Some(&ActionId::from_static("a.v1.apps")),
            "父项必须保留"
        );
    }

    /// `0` 视为 `1`，避免把结果区永久清空。
    #[test]
    fn zero_result_limit_is_clamped_to_one() {
        let mut st = PanelState::new();
        st.set_result_limit(0);
        assert_eq!(st.result_limit(), 1);
        st.set_result_limit(50);
        assert_eq!(st.result_limit(), 50);
    }

    /// 搜索落定：唯一结果且标记 auto_invoke（关键词直接命中）时自动执行（Invoke）。
    #[test]
    fn search_settled_with_single_auto_invoke_result_auto_invokes() {
        let mut st = visible_manual_panel();
        st.update_at(PanelEvent::InputChanged("ocr".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![auto_route("flick.builtin.ocr.v1.recognize", "识别图片文字", 1.0)],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert_eq!(actions.len(), 1, "唯一结果应自动触发一次调用");
        match &actions[0] {
            PanelAction::SendToHost(UiToHost::Invoke { target, .. }) => {
                assert_eq!(target.action_id().unwrap().as_str(), "flick.builtin.ocr.v1.recognize");
            }
            other => panic!("expected Invoke, got {other:?}"),
        }
        assert!(st.active_invocation.is_some(), "自动执行应进入「执行中」以承载可视反馈");
    }

    /// 搜索落定：多结果不自动执行，保持列表由用户选择。
    #[test]
    fn search_settled_with_multiple_results_does_not_auto_invoke() {
        let mut st = visible_manual_panel();
        st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![
                    action_route("a.v1.one", "One", 2.0),
                    action_route("a.v1.two", "Two", 1.0),
                ],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "多结果不应自动执行");
        assert!(st.active_invocation.is_none());
    }

    /// 唯一结果但未标记 auto_invoke（如常驻引擎行）：不自动执行，停在列表。
    #[test]
    fn search_settled_single_plain_result_does_not_auto_invoke() {
        let mut st = visible_manual_panel();
        st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("web:engine:google", "Google", 1.0)],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "未标记 auto_invoke 的唯一结果不自动执行");
        assert!(st.active_invocation.is_none());
    }

    /// 唯一 auto_invoke 结果 + 图片输入：不自动执行（例如只有 OCR 被召回）。
    #[test]
    fn search_settled_auto_result_with_image_input_does_not_auto_invoke() {
        let mut st = visible_manual_panel();
        // 模拟粘贴图片：InputCaptured 带 image。
        let mut snap = SearchInputSnapshot::text(String::new(), InputSource::Manual);
        snap.image = Some(ImageData {
            mime: "image/png".into(),
            bytes: vec![0u8; 4],
        });
        st.update_at(PanelEvent::InputCaptured(snap), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![auto_route("flick.builtin.ocr.v1.recognize", "识别图片文字", 1.0)],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "图片输入下不自动执行");
        assert!(st.active_invocation.is_none());
    }

    /// 唯一 auto_invoke 结果 + 文件输入：不自动执行。
    #[test]
    fn search_settled_auto_result_with_file_input_does_not_auto_invoke() {
        let mut st = visible_manual_panel();
        let mut snap = SearchInputSnapshot::text("report.pdf", InputSource::Manual);
        snap.files = vec![FileInput {
            uri: "file:///tmp/report.pdf".into(),
            display_name: "report.pdf".into(),
            extension: Some("pdf".into()),
            is_dir: false,
            mime: Some("application/pdf".into()),
        }];
        st.update_at(PanelEvent::InputCaptured(snap), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![auto_route("a.v1.open_file", "打开文件", 1.0)],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "文件输入下不自动执行");
        assert!(st.active_invocation.is_none());
    }

    /// 契约：动作返回 `NeedsInput` → 面板进入搜索模式（借搜索框补参，无需 Surface）。
    #[test]
    fn needs_input_enters_search_mode_with_label_and_prefill() {
        let mut st = visible_manual_panel();
        st.query = "goo".into();
        // 模拟唯一 auto_invoke 命中后自动执行的调用。
        let action_id = ActionId::from_static("flick.builtin.web_search.search");
        st.last_invoke_target = Some(InvocationTarget::action_with_input(
            action_id.clone(),
            ActionInput::plain_text("").with_fields({
                let mut f = std::collections::BTreeMap::new();
                f.insert("engine".to_string(), "google".to_string());
                f
            }),
        ));
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);

        let actions = st.update_at(
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "query".into(),
                    label: "Google".into(),
                    placeholder: "在 Google 搜索…".into(),
                    prefill: String::new(),
                },
                plugin_icon: None,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "进入搜索模式本身不向下发调用");
        let sm = st.search_mode().expect("应进入搜索模式");
        assert_eq!(sm.label, "Google");
        assert_eq!(sm.field, "query");
        assert_eq!(sm.placeholder, "在 Google 搜索…");
        // 引擎字段必须保留在补参目标上，否则重提时动作会再次索要引擎。
        match &sm.target {
            InvocationTarget::Action { input, .. } => {
                assert_eq!(input.field("engine"), Some("google"));
            }
            other => panic!("补参目标应保留引擎字段，实际 {other:?}"),
        }
    }

    /// 契约：搜索模式里补完输入按回车 → 用保留下来的 fields + 新文本重提。
    #[test]
    fn search_mode_submit_resubmits_with_retained_fields_and_new_text() {
        let mut st = visible_manual_panel();
        let action_id = ActionId::from_static("flick.builtin.web_search.search");
        st.last_invoke_target = Some(InvocationTarget::action_with_input(
            action_id.clone(),
            ActionInput::plain_text("").with_fields({
                let mut f = std::collections::BTreeMap::new();
                f.insert("engine".to_string(), "google".to_string());
                f
            }),
        ));
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);
        st.update_at(
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "query".into(),
                    label: "Google".into(),
                    placeholder: "在 Google 搜索…".into(),
                    prefill: String::new(),
                },
                plugin_icon: None,
            },
            Instant::now(),
        );

        // 用户在搜索框输入关键词。
        st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
        let actions = st.update_at(PanelEvent::Submitted, Instant::now());
        match actions.as_slice() {
            [PanelAction::SendToHost(UiToHost::Invoke { target, .. })] => {
                let InvocationTarget::Action { action_id: aid, input } = target else {
                    panic!("应为 Action 目标");
                };
                assert_eq!(aid, &action_id);
                assert_eq!(input.text, "rust", "新文本应带入");
                assert_eq!(input.field("engine"), Some("google"), "引擎字段应保留");
            }
            other => panic!("补参提交应发 Invoke，实际 {other:?}"),
        }
    }

    /// 搜索落定：零结果不自动执行。
    #[test]
    fn search_settled_with_no_results_does_nothing() {        let mut st = visible_manual_panel();
        st.update_at(PanelEvent::InputChanged("zzz".into()), Instant::now());
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty());
    }

    /// 搜索模式下（补参会话）落定不自动执行，避免抢用户补参。
    #[test]
    fn search_settled_in_search_mode_does_not_auto_invoke() {
        let mut st = visible_manual_panel();
        // 先进入搜索模式（模拟 NeedsInput 完成）。
        st.search_mode = Some(SearchModeState {
            target: InvocationTarget::action_with_input(
                ActionId::from_static("web.v1.search"),
                ActionInput::plain_text(""),
            ),
            field: "query".into(),
            label: "网页搜索".into(),
            placeholder: "输入…".into(),
            prefill: String::new(),
            plugin_icon: None,
        });
        st.update_at(PanelEvent::InputChanged("x".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.one", "One", 1.0)],
            },
            Instant::now(),
        );
        let actions = st.update_at(
            PanelEvent::SearchSettled {
                generation: st.generation,
            },
            Instant::now(),
        );
        assert!(actions.is_empty(), "搜索模式落定不应自动执行");
    }

    /// 陈旧代次的落定信号被丢弃。
    #[test]
    fn stale_search_settled_is_dropped() {
        let mut st = visible_manual_panel();
        st.update_at(PanelEvent::InputChanged("ocr".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.one", "One", 1.0)],
            },
            Instant::now(),
        );
        let stale = st.generation.next();
        let actions = st.update_at(
            PanelEvent::SearchSettled { generation: stale },
            Instant::now(),
        );
        assert!(actions.is_empty(), "陈旧代次落定应丢弃");
    }

    /// 输入 `ho` 得到 A，再输入 `host` 得到 B：B 整批替换 A（不跨查询累积）。
    #[test]
    fn later_batch_replaces_previous_results() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            Instant::now(),
        );
        assert_eq!(st.routes.len(), 1);

        st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
        // 输入过程中保留旧行，避免结果区闪烁。
        assert_eq!(st.routes.len(), 1, "typing keeps previous rows until new batch");

        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.hosts", "Hosts", 2.0)],
            },
            Instant::now(),
        );
        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["Hosts"], "new batch must replace old rows");
        assert_eq!(st.selection.total, 1);
    }

    /// 同一 Action 在连续两批中出现时，后一批的分数直接覆盖前一批。
    #[test]
    fn later_batch_replaces_duplicate_rows() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            Instant::now(),
        );

        st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 2.0)],
            },
            Instant::now(),
        );

        assert_eq!(st.routes.len(), 1);
        assert_eq!(st.routes[0].score, 2.0);
    }

    /// Esc 清空查询与结果，然后仍然隐藏面板（照常发 SearchPanelClosed）。
    #[test]
    fn escape_clears_query_and_results() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            Instant::now(),
        );

        let actions = st.update_at(PanelEvent::EscapePressed, Instant::now());
        assert!(st.query.is_empty());
        assert!(st.routes.is_empty());
        assert_eq!(st.selection.total, 0);
        assert!(!st.visible);
        assert!(
            actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)),
            "Esc must still report panel closed, got {actions:?}"
        );
    }

    /// 隐藏面板后重新显示：旧结果不会被带入新会话。
    #[test]
    fn hide_clears_results() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            Instant::now(),
        );

        st.update_at(PanelEvent::Hide, Instant::now());
        st.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            Instant::now(),
        );
        st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.hosts", "Hosts", 2.0)],
            },
            Instant::now(),
        );

        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Hosts"],
            "hidden panel must drop old accumulation"
        );
    }

    /// 面板隐藏后（会话已结束、代次未推进），同代次的迟到 `Routes` 批次必须被丢弃。
    #[test]
    fn routes_after_hide_are_dropped() {
        let mut st = visible_manual_panel();
        let generation = st.generation;

        st.update_at(PanelEvent::Hide, Instant::now());
        // 隐藏不推进代次，模拟两阶段下 `Routes` 与隐藏交错到达。
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.late", "Late", 1.0)],
            },
            Instant::now(),
        );

        assert!(st.routes.is_empty(), "routes after hide must be dropped");
        assert_eq!(st.selection.total, 0);
    }

    /// 面板隐藏后（会话已结束、代次未推进），同代次的迟到 `ExecutionResults`
    /// 必须被丢弃，不得把孤儿子项写回 `self.routes` 重新点亮结果区。
    #[test]
    fn execution_results_after_hide_are_dropped() {
        let mut st = visible_manual_panel();
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.one", "A", 1.0)],
            },
            Instant::now(),
        );

        st.update_at(PanelEvent::Hide, Instant::now());
        // 同代次执行项在隐藏后到达：应被丢弃而非写回。
        st.update_at(
            PanelEvent::ExecutionResults {
                generation,
                items: vec![execution_route("a.v1.one", "Orphan", 0.0)],
            },
            Instant::now(),
        );

        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert!(
            !titles.contains(&"Orphan"),
            "execution results after hide must be dropped, got {titles:?}"
        );
    }

    /// resume 窗口内快速重开：隐藏前同代次在途的执行项必须在重开后被判为
    /// 陈旧丢弃，避免无父 Action 的孤儿执行项混入新会话。
    #[test]
    fn resume_within_window_invalidates_old_execution_results() {
        let mut st = visible_manual_panel();
        st.set_autoclear(Duration::from_secs(10));
        let now = Instant::now();
        let stale_gen = st.generation;

        // 隐藏前先造一个父 Action。
        st.update_at(
            PanelEvent::Routes {
                generation: stale_gen,
                items: vec![action_route("p.v1.parent", "父", 1.0)],
            },
            now,
        );
        assert_eq!(st.routes.len(), 1);

        st.update_at(PanelEvent::Hide, now);
        // 1s 后重开，仍在 10s 自动清空窗口内（不触发 reset_expired_session）。
        // 重开视为新会话：旧候选被清空，不再点亮结果区。
        let actions = st.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            now + Duration::from_secs(1),
        );
        assert!(
            st.routes.is_empty(),
            "reopened panel must clear previous candidates"
        );
        // visible_manual_panel() 的 query 为空，重开不应触发重新查询。
        assert!(
            actions.is_empty(),
            "empty query should not requery on reopen, got {actions:?}"
        );

        // 隐藏前同代次的在途执行项在重开后到达：应被判为陈旧丢弃。
        st.update_at(
            PanelEvent::ExecutionResults {
                generation: stale_gen,
                items: vec![execution_route("p.v1.parent", "child", 0.0)],
            },
            now + Duration::from_secs(1),
        );

        // 结果区仍为空：陈旧执行项不会点亮结果区。
        assert!(
            st.routes.is_empty(),
            "stale execution must not light up results in resumed session"
        );
    }

    /// resume 窗口内快速重开且输入非空：应清空旧候选并让宿主按当前输入重新查询。
    #[test]
    fn resume_within_window_requeries_and_clears_routes() {
        let mut st = visible_manual_panel();
        st.set_autoclear(Duration::from_secs(10));
        let now = Instant::now();

        st.update_at(PanelEvent::InputChanged("ho".into()), now);
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            now,
        );
        assert_eq!(st.routes.len(), 1);

        st.update_at(PanelEvent::Hide, now);
        // 1s 后重开（仍在 resume 窗口内）。
        let actions = st.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            now + Duration::from_secs(1),
        );

        // 重开推进代次并按当前输入（"ho"）重新查询。
        assert!(
            actions.iter().any(|action| matches!(
                action,
                PanelAction::SendToHost(UiToHost::QueryChanged { generation, .. })
                    if *generation == st.generation
            )),
            "reopen with non-empty input must requery, got {actions:?}"
        );
        assert!(
            st.routes.is_empty(),
            "reopened panel must clear previous candidates"
        );
    }

    /// 附件输入（非手动）只替换，不累积。
    #[test]
    fn attachment_input_replaces_instead_of_accumulating() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.host", "Host", 1.0)],
            },
            Instant::now(),
        );

        let file = flick_domain::FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        st.update_at(
            PanelEvent::InputCaptured(SearchInputSnapshot::files(
                vec![file],
                InputSource::DragDrop,
            )),
            Instant::now(),
        );
        // 非手动输入必须立刻清掉旧结果。
        assert!(st.routes.is_empty());

        st.update_at(
            PanelEvent::Routes {
                generation: st.generation,
                items: vec![action_route("a.v1.file", "File Action", 1.0)],
            },
            Instant::now(),
        );
        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["File Action"]);
    }

    /// 旧代次的迟到批次必须被丢弃。
    #[test]
    fn late_old_generation_batch_is_dropped() {
        let mut st = visible_manual_panel();

        st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
        let old_generation = st.generation;
        st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());

        st.update_at(
            PanelEvent::Routes {
                generation: old_generation,
                items: vec![action_route("a.v1.stale", "Stale", 9.0)],
            },
            Instant::now(),
        );
        assert!(st.routes.is_empty());
    }

    /// 执行项插在父 Action 之后，其余候选顺序不变。
    #[test]
    fn execution_results_insert_after_parent_action() {
        let mut st = visible_manual_panel();
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![
                    action_route("a.v1.one", "A", 1.0),
                    action_route("b.v1.two", "B", 0.9),
                ],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::ExecutionResults {
                generation,
                items: vec![execution_route("a.v1.one", "A child", 0.0)],
            },
            Instant::now(),
        );
        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "A child", "B"]);
        assert_eq!(st.selection.total, 3);
    }

    /// 代次不符的执行项直接丢弃。
    #[test]
    fn stale_execution_results_are_dropped() {
        let mut st = visible_manual_panel();
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.one", "A", 1.0)],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::ExecutionResults {
                generation: generation.next(),
                items: vec![execution_route("a.v1.one", "A child", 0.0)],
            },
            Instant::now(),
        );
        assert_eq!(st.routes.len(), 1);
        assert_eq!(st.routes[0].title, "A");
    }

    /// 同代次后续 `Routes` 批次整批替换（含此前的执行项），不跨批次保留。
    #[test]
    fn next_routes_batch_replaces_execution_items() {
        let mut st = visible_manual_panel();
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.one", "A", 1.0)],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::ExecutionResults {
                generation,
                items: vec![execution_route("a.v1.one", "A child", 0.0)],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("b.v1.two", "B", 0.5)],
            },
            Instant::now(),
        );
        let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["B"], "a later batch replaces the whole list");
    }

    /// 执行项合并后继承父项分数。
    #[test]
    fn execution_item_inherits_parent_score() {
        let mut st = visible_manual_panel();
        let generation = st.generation;
        st.update_at(
            PanelEvent::Routes {
                generation,
                items: vec![action_route("a.v1.one", "A", 0.8)],
            },
            Instant::now(),
        );
        st.update_at(
            PanelEvent::ExecutionResults {
                generation,
                items: vec![execution_route("a.v1.one", "A child", 0.0)],
            },
            Instant::now(),
        );
        assert_eq!(st.routes[1].score, 0.8);
    }
    /// 缺参动作应进入搜索模式：输入不触发全局查询，提交时用原目标补参。
    #[test]
    fn needs_input_enters_search_mode_and_submit_refills_target() {
        let mut st = visible_manual_panel();
        let action_id = ActionId::from_static("flick.builtin.web_search.v1.open");
        st.last_invoke_target = Some(InvocationTarget::action_with_input(
            action_id.clone(),
            ActionInput::plain_text(""),
        ));
        let invocation_id = InvocationId::new();
        st.active_invocation = Some(invocation_id);

        st.update_at(
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "query".into(),
                    label: "网页搜索".into(),
                    placeholder: "输入要搜索的内容…".into(),
                    prefill: String::new(),
                },
                plugin_icon: None,
            },
            Instant::now(),
        );
        assert!(st.search_mode.is_some(), "NeedsInput 应进入搜索模式");

        // 搜索模式下输入变化只更新文本，不产生宿主动作。
        let actions = st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, PanelAction::SendToHost(UiToHost::QueryChanged { .. }))),
            "搜索模式不应触发 QueryChanged"
        );

        let actions = st.update_at(PanelEvent::Submitted, Instant::now());
        let Some(PanelAction::SendToHost(UiToHost::Invoke { target, .. })) =
            actions.into_iter().next()
        else {
            panic!("应发出 Invoke");
        };
        match target {
            InvocationTarget::Action { action_id: id, input } => {
                assert_eq!(id, action_id);
                assert_eq!(input.text, "rust");
            }
            other => panic!("目标应为 Action，实际 {other:?}"),
        }
    }
}
