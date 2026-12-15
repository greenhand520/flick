//! 一次搜索面板会话的逻辑状态（`PanelState`）。

use flick_domain::*;
use std::time::{Duration, Instant};

use flick_search::merge_execution_results;

use super::DEFAULT_RESULT_LIMIT;
use super::events::{PanelAction, PanelEvent};
use super::selection::SelectionState;

/// 按展示段稳定排序：关键词段 → 网格匹配段 → 列表段；段内保持原顺序（分数序）。
///
/// 排序口径与面板渲染分段共用 [`SearchResult::section`]，保证 routes 的顺序
/// 与用户看到的分段顺序一致（回车默认执行第一条即首段首条）。
fn sort_routes_by_group(routes: &mut [SearchResult]) {
    routes.sort_by_key(|r| r.section());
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
    /// 正在跑的调用最近推来的一块增量；实测没有时为空。
    ///
    /// 只留**最后一块**：面板只有一行位置，滚动历史没有落点。结果列表类的
    /// 增量要展示就得另开一栏，那是另一个设计。
    pub progress: Option<ActionUpdate>,
    pub last_outcome: Option<ActionOutcome>,
    /// 当前打开的 Surface（若在 Surface 会话中）。非 Surface 结果仍放 `last_outcome`。
    pub(super) opened_surface: Option<SurfaceOpen>,
    pub runtime_status: RuntimeStatus,
    pub activation_token: Option<String>,
    pub activation_token_applied: bool,
    /// 当前打开的 Surface 会话（若有）。
    pub(super) surface_session: Option<SurfaceSessionId>,
    /// Surface 是否处于「搜索模式」（输入变化只触发 SearchChanged，不清结果）。
    pub(super) surface_search: bool,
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
    pub(super) search_mode: Option<SearchModeState>,
    /// 最近一次发起调用的目标（缺参重提时用来重建目标并保留既有字段）。
    pub(super) last_invoke_target: Option<InvocationTarget>,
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
            progress: None,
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
        // 先按「进入 Surface 前」的当前状态抓快照，再改写 `self.query` 等字段。
        // 否则 `self.query = query` 会先用 Surface 的初始查询（搜索面板首开为
        // 空串）覆盖掉用户的真实输入，导致 `pre_surface.query` 永远为空；退出
        // Surface 时把空查询恢复回去，`on_submitted` 的 `has_input` 守卫不成立，
        // 点击任何结果都不再触发执行。路由/选中/代次同理须在改写前抓取。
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
        self.query = query;
        self.pending_query.clone_from(&self.query);
        self.input = SearchInputSnapshot::text(self.query.clone(), InputSource::Manual);
        self.opened_surface = Some(open);
        self.surface_session = self.opened_surface.as_ref().map(|o| o.session_id);
        self.surface_search = surface_search;
        self.surface_entered_at = Some(now);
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
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome,
                plugin_icon,
            } => self.on_invocation_completed(invocation_id, outcome, plugin_icon, now),
            PanelEvent::ActionProgress { stream: _, update } => self.on_action_progress(update),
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
        self.progress = None;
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
            actions.push(PanelAction::SendToHost(UiToHost::Surface(
                SurfaceEvent::Closed { session_id: session },
            )));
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
        let actions = vec![PanelAction::SendToHost(UiToHost::Surface(
            SurfaceEvent::Closed { session_id: session },
        ))];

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
                user_moved: true,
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
            let entry = match target {
                InvocationTarget::Action { action_id, input } => {
                    Entry::Invocation(flick_domain::EntryInvocation {
                        action_id,
                        item_id: String::new(),
                        input,
                        display: None,
                    })
                }
                other => Entry::Surface(other),
            };
            return vec![PanelAction::SendToHost(UiToHost::Invoke {
                generation: Some(self.generation),
                result_id: format!("needs-input:{}", mode.field),
                invocation_id,
                entry,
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
    /// 结果行自带 `Entry`，统一走 `Invoke`：普通 Action 用行自带 input 为基底，
    /// 只把 `text` 换成当前输入（保留行里声明的字段，如引擎/站点 id）；带实例
    /// 身份的执行项（provider 结果）保留其自带 input 直接重执行。
    fn invoke_result(&mut self, result: &SearchResult) -> Vec<PanelAction> {
        let invocation_id = InvocationId::new();
        self.active_invocation = Some(invocation_id);

        let entry = match &result.entry {
            Entry::Invocation(inv) => {
                let mut input = inv.input.clone();
                // 附件（文件/图片）永远用当前面板输入覆盖：provider 结果行在搜索
                // 阶段拿不到附件，拖入文件后点应用/网页结果要能带上它。
                let current = self.input.to_action_input();
                input.files = current.files;
                input.image = current.image;
                // 文本覆盖规则：
                // - 关键词命中行（如搜索引擎入口）的 `input.text` 已是剥离关键词后的
                //   真搜索词（`goo rust`→`rust`、`gg`→空串），必须保留，否则空串会被
                //   当前整条输入覆盖回 `gg`，直接开浏览器搜关键词。
                // - 带实例身份的 provider 结果行（apps/web）文本是搜索阶段快照，仍以
                //   当前输入为准更直观；但其结构化 `fields`（id/engine/site）保留。
                // - 普通 Action 行用当前输入覆盖文本。
                if result.group_kind != ResultGroupKind::Keyword {
                    input.text = current.text;
                    input.kind = current.kind;
                }
                Entry::Invocation(flick_domain::EntryInvocation {
                    action_id: inv.action_id.clone(),
                    item_id: inv.item_id.clone(),
                    input,
                    display: inv.display.clone(),
                })
            }
            Entry::Surface(target) => Entry::Surface(target.clone()),
        };

        self.last_invoke_target = Some(entry.clone().into_target());
        vec![PanelAction::SendToHost(UiToHost::Invoke {
            generation: Some(self.generation),
            result_id: result.id.clone(),
            invocation_id,
            entry,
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
        sort_routes_by_group(&mut self.routes);
        self.apply_display_limit();
        self.selection.reset_for(&self.routes);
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
    /// 分数继承父项。具体合并语义见 [`flick_search::merge::merge_execution_batch`]。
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
        sort_routes_by_group(&mut self.routes);
        self.apply_display_limit();
        // 用户已手动选择时保留其选中项，否则把选中重落到关键词组第一条。
        if self.selection.user_moved {
            self.selection.set_total(self.routes.len());
        } else {
            self.selection.reset_for(&self.routes);
        }
        vec![]
    }

    /// 收下一块过程中的增量。
    ///
    /// 没有进行中的调用时直接丢：插件进程可能在面板已经收尾之后才把最后一
    /// 块吐出来，贴到下一条调用上就成了串台。
    fn on_action_progress(&mut self, update: ActionUpdate) -> Vec<PanelAction> {
        if self.active_invocation.is_none() {
            return vec![];
        }
        self.progress = Some(update);
        vec![]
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
        self.progress = None;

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
            // 进入补参搜索模式后，搜索框下方的结果应全部隐藏：
            // 清空候选与选中，避免旧结果残留在补参输入框下方。
            self.routes.clear();
            self.selection.set_total(0);
            self.query.clone_from(prefill);
            self.pending_query.clone_from(prefill);
            self.input = SearchInputSnapshot::text(prefill.clone(), InputSource::Manual);
            // 进入补参搜索模式后，提示已由搜索框占位文字 + 作用域身份 chip 表达，
            // 不再在搜索框下方渲染「需要输入：…」这一行（与 uTools 借输入框补参一致）。
            self.last_outcome = None;
            return vec![];
        }

        // 搜索模式下的调用成功完成：本次补参结束，退出搜索模式回到全局搜索。
        self.search_mode = None;

        // 运行时不再经 InvocationCompleted 返回 Surface（首开走 SurfaceOpened 通道），
        // 这里只需清掉可能残留的 Surface 会话标记。
        self.surface_session = None;
        self.surface_search = false;

        // 「用完即走」的结果（打开浏览器/外部程序/文件）执行完应隐藏面板，
        // 对齐 uTools：面板让位给前台应用。返回内容给面板展示的结果
        //（Data/Text/Error 等）仍留在面板可见。
        if let Some(actions) = self.hide_after_execution(&outcome, _now) {
            return actions;
        }

        // `Notice` 由守护进程转成系统通知，面板不显示；若留在 `last_outcome`，
        // 布局会按「有结果」预留一行高度却渲染不出内容。
        if !matches!(outcome, ActionOutcome::Notice { .. }) {
            self.last_outcome = Some(outcome);
        }
        vec![]
    }

    /// 「用完即走」类结果的退场处理：`Notice`/`Url`/`File` 属于打开外部
    /// 目标的副作用，执行完不应再占面板，直接隐藏窗口让位给前台应用。
    ///
    /// 返回 `Some(actions)` 表示已隐藏面板（调用方应立即返回这些动作）；
    /// 返回 `None` 表示该结果需要在面板内继续展示，按常态写入 `last_outcome`。
    fn hide_after_execution(
        &mut self,
        outcome: &ActionOutcome,
        now: Instant,
    ) -> Option<Vec<PanelAction>> {
        let fire_and_forget = matches!(
            outcome,
            ActionOutcome::Notice { .. }
                | ActionOutcome::Url(_)
                | ActionOutcome::File(_)
        );
        if !fire_and_forget || !self.visible {
            return None;
        }
        // 复用与 Esc/失焦一致的隐藏路径（发 SearchPanelClosed、释放 Surface 会话等）。
        Some(self.on_hide(now))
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
