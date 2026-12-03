//! 应用协调器 —— UI 与 Runtime 之间的中央枢纽。
//!
//! `ApplicationCoordinator` 接收 UI 事件和意图，将工作委托给
//! `RuntimePort`，并通过 `HostEventSink` 发出 `HostToUi` 事件。
//! 它与运行时无关：使用 `async_trait`，不依赖任何特定的异步运行时。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use flick_domain::{
    ActionError, ActionId, ActionInput, ActionOutcome, Deadline, HostToUi, InputContext,
    InvocationId, InvocationRequest, InvocationResult, InvocationSource, InvocationTarget, QueryGeneration,
    UiIntent, UiToHost,
};

use flick_search::project_route_item;

use crate::invocation::InvocationService;
use crate::ports::{HostEventSink, RuntimePort};
use crate::query::QueryTracker;
use crate::usage::InMemoryUsageStore;

/// 连接 UI 事件与 Flick Runtime 的中央协调器。
///
/// # 线程安全
///
/// 所有字段均为 `Send + Sync`。协调器设计为可被包装在 `Arc` 中，
/// 并在异步任务之间共享。
pub struct ApplicationCoordinator {
    runtime: Arc<dyn RuntimePort>,
    sink: Arc<dyn HostEventSink>,
    query_tracker: Arc<QueryTracker>,
    /// 最近一次发出的路由快照（同步锁，临界区内不做 `.await`）。
    routes: Mutex<RouteSnapshot>,
    panel_visible: AtomicBool,
    /// 使用频率存储（frecency）；与注入 Runtime 的是同一份。
    usage: Arc<dyn flick_domain::UsageStore>,
    /// 缺参动作的待补全目标：面板搜索模式提交时用它重建请求。
    pending_needs_input: Arc<Mutex<Option<flick_domain::InvocationTarget>>>,
}

/// 一条已发出的候选：代次 + 结果行标识 + 该行指向的目标。
#[derive(Debug, Clone)]
struct SnapshotEntry {
    /// 该候选所属的查询代次。
    generation: QueryGeneration,
    /// 结果行的稳定标识（`RouteItem::item_id`）。
    result_id: String,
    /// 该行点击后应执行的目标（记录时不含具体输入）。
    target: InvocationTarget,
}

/// 本面板会话内已发出的候选集合，用于校验 UI 回传的候选身份。
///
/// 设计文档 §12.2-3 要求 `Invoke` 携带 `generation + result_id + target`。
/// 校验必须命中「同代次、同结果行、同目标」的已发出项；面板会话结束
/// （`SearchPanelClosed`）时清空。
#[derive(Debug, Default)]
struct RouteSnapshot {
    /// 已发出过的全部候选（按 `(generation, result_id)` 去重）。
    entries: Vec<SnapshotEntry>,
    /// 见过的最大代次，用于拒绝 UI 不可能持有的「未来代次」。
    latest_generation: Option<QueryGeneration>,
    /// 最近一次查询的输入，按代次保存；`ExecutionActivated` 靠它取回附件。
    ///
    /// 只保留最新代次：旧代次的执行项已被新查询替换，其激活会被代次校验
    /// 挡掉，因此不需要历史累积。
    input: Option<(QueryGeneration, ActionInput)>,
}

/// 目标是否指向同一实体。
///
/// 记录快照时 `Action` 目标不带输入，UI 提交时会带上真实输入，因此比较
/// Action 只比 `action_id`；Surface 只比 `surface_id`。
fn same_target(left: &InvocationTarget, right: &InvocationTarget) -> bool {
    match (left, right) {
        (
            InvocationTarget::Action {
                action_id: left_id, ..
            },
            InvocationTarget::Action {
                action_id: right_id,
                ..
            },
        ) => left_id == right_id,
        (
            InvocationTarget::Surface {
                plugin_id: left_plugin,
                surface_id: left_id,
                ..
            },
            InvocationTarget::Surface {
                plugin_id: right_plugin,
                surface_id: right_id,
                ..
            },
        ) => left_plugin == right_plugin && left_id == right_id,
        _ => false,
    }
}

impl RouteSnapshot {
    /// 并入一次已发出的结果集。
    fn record(&mut self, generation: QueryGeneration, items: &[flick_domain::SearchResult]) {
        self.latest_generation = Some(match self.latest_generation {
            Some(latest) if latest >= generation => latest,
            _ => generation,
        });
        for item in items {
            match self
                .entries
                .iter_mut()
                .find(|entry| entry.generation == generation && entry.result_id == item.id)
            {
                Some(entry) => entry.target = item.target.clone(),
                None => self.entries.push(SnapshotEntry {
                    generation,
                    result_id: item.id.clone(),
                    target: item.target.clone(),
                }),
            }
        }
    }

    /// 候选是否属于本会话已发出的集合；未来代次一律拒绝。
    fn contains(&self, generation: QueryGeneration, result_id: &str, target: &InvocationTarget) -> bool {
        if self
            .latest_generation
            .is_some_and(|latest| generation > latest)
        {
            return false;
        }
        self.entries.iter().any(|entry| {
            entry.generation == generation
                && entry.result_id == result_id
                && same_target(&entry.target, target)
        })
    }

    /// 记录本次查询的输入，供同代次的执行项激活时取用。
    fn record_input(&mut self, generation: QueryGeneration, input: ActionInput) {
        self.input = Some((generation, input));
    }

    /// 取指定代次的输入；代次不匹配或尚未记录时返回 `None`。
    fn input_for(&self, generation: QueryGeneration) -> Option<ActionInput> {
        match &self.input {
            Some((stored, input)) if *stored == generation => Some(input.clone()),
            _ => None,
        }
    }

    /// 面板会话结束时清空。
    fn clear(&mut self) {
        self.entries.clear();
        self.latest_generation = None;
        self.input = None;
    }
}

impl ApplicationCoordinator {
    /// 用内存统计构造（兼容既有调用方）。
    pub fn new(runtime: Arc<dyn RuntimePort>, sink: Arc<dyn HostEventSink>) -> Self {
        Self::new_with_usage(runtime, sink, Arc::new(InMemoryUsageStore::new()))
    }

    /// 用外部注入的使用统计构造（守护进程用 SQLite 实现）。
    pub fn new_with_usage(
        runtime: Arc<dyn RuntimePort>,
        sink: Arc<dyn HostEventSink>,
        usage: Arc<dyn flick_domain::UsageStore>,
    ) -> Self {
        // 让 Runtime 的检索也能读到同一份 frecency 数据。
        runtime.set_usage_store(Arc::clone(&usage));
        Self {
            runtime: Arc::clone(&runtime),
            sink,
            query_tracker: Arc::new(QueryTracker::new()),
            routes: Mutex::new(RouteSnapshot::default()),
            panel_visible: AtomicBool::new(false),
            usage,
            pending_needs_input: Arc::new(Mutex::new(None)),
        }
    }

    /// 返回使用频率存储（测试与诊断用）。
    pub fn usage_store(&self) -> Arc<dyn flick_domain::UsageStore> {
        Arc::clone(&self.usage)
    }

    // ── UI → Host 消息处理 ────────────────────────────────────────

    /// 处理来自 UI 的消息。
    ///
    /// `UiToHost` 的每个变体都会被分派到相应的
    /// 运行时 / 接收器调用。
    pub async fn handle_ui(&self, event: UiToHost) {
        match event {
            UiToHost::QueryChanged { generation, input } => {
                // 在调用运行时之前记录最新的代次。
                self.query_tracker.set_current(generation);

                let action_input = input.to_action_input();
                let context = InputContext::from_snapshot(generation, &input);

                // 阶段一：纯内存路由，立刻出首屏。
                let action_items = self.runtime.route_input(&context).await;
                // 插件本身也是候选：插件页 / 浏览插件动作两行，排在动作结果之前。
                let plugin_items = self.runtime.search_plugins(&context).await;
                if !self.query_tracker.is_current(generation) {
                    // 有更新的查询取代了此查询 —— 静默丢弃。
                    return;
                }
                // 协议层统一用 `SearchResult`；`RouteItem` 只是 runtime 内部形态。
                let mut results: Vec<flick_domain::SearchResult> = plugin_items;
                results.extend(action_items.iter().map(project_route_item));
                // 留下快照供后续 `Invoke` 做候选身份校验（§12.2-3）。
                // 快照只记录 action candidates：执行项走 `ExecutionActivated` 分支。
                if let Ok(mut snapshot) = self.routes.lock() {
                    snapshot.record(generation, &results);
                    // 附件按代次保管：执行项激活时按同代次取回，UI 不参与。
                    snapshot.record_input(generation, action_input.clone());
                }
                self.sink.send(HostToUi::Routes {
                    generation,
                    items: results,
                });

                // 阶段二：搜索阶段执行放到后台任务，让更新的代次能立刻取消在途搜索
                // （取消令牌由 runtime 内部管理，协调器只负责传代次）。
                let runtime = Arc::clone(&self.runtime);
                let sink = Arc::clone(&self.sink);
                let tracker = Arc::clone(&self.query_tracker);
                tokio::spawn(async move {
                    let execution_items = runtime.search_invoke(generation, action_input).await;
                    if execution_items.is_empty() || !tracker.is_current(generation) {
                        return;
                    }
                    let results: Vec<flick_domain::SearchResult> =
                        execution_items.iter().map(project_route_item).collect();
                    sink.send(HostToUi::ExecutionResults {
                        generation,
                        items: results,
                    });
                });
            }

            UiToHost::ExecutionActivated {
                generation,
                parent_action_id,
                invocation_id,
                item_id,
                event,
            } => {
                // 旧代次的 Execution 项已被新搜索替换，激活事件直接丢弃。
                if !self.query_tracker.is_current(generation) {
                    return;
                }
                let item_id = item_id.unwrap_or_default();
                // 取回产生该条目的那次查询的输入；取不到时退化为「无输入」，
                // 与不带附件的行为一致，不新增错误路径。
                let input = self
                    .routes
                    .lock()
                    .ok()
                    .and_then(|snapshot| snapshot.input_for(generation))
                    .unwrap_or_else(ActionInput::none);
                let runtime = Arc::clone(&self.runtime);
                let sink = Arc::clone(&self.sink);
                let usage = Arc::clone(&self.usage);
                let usage_action_id = parent_action_id.clone();
                tokio::spawn(async move {
                    if let Some(outcome) = runtime
                        .execution_event(parent_action_id, &item_id, event, input)
                        .await
                    {
                        if !outcome_is_error(&outcome) {
                            usage.record_use(&usage_action_id);
                        }
                        sink.send(HostToUi::InvocationCompleted {
                            invocation_id,
                            outcome,
                        });
                    }
                });
                // `None` 表示父 Action 未实现该事件（no-op），无需回送错误。
            }

            UiToHost::Invoke {
                generation,
                result_id,
                invocation_id,
                target,
            } => {
                // 候选身份校验：拒绝陈旧代次、不在结果集中的行、被替换过的目标。
                // 拒绝也要回 `InvocationCompleted`，否则 UI 会一直停在
                // 「调用中」状态（`active_invocation` 不会被清掉）。
                let known = self
                    .routes
                    .lock()
                    .map(|snapshot| snapshot.contains(generation, &result_id, &target))
                    .unwrap_or(false);
                // 缺参后的重提：目标来自已完成调用的 `NeedsInput.submit`，不在候选快照里。
                let pending = {
                    let guard = self.pending_needs_input.lock().ok();
                    guard
                        .as_ref()
                        .and_then(|slot| slot.as_ref())
                        .filter(|pending| pending.action_id() == target.action_id())
                        .cloned()
                };
                if !known && pending.is_none() {
                    self.sink.send(HostToUi::InvocationCompleted {
                        invocation_id,
                        outcome: ActionOutcome::Error(ActionError::UnknownAction {
                            action_id: target
                                .action_id()
                                .map(ActionId::to_string)
                                .unwrap_or(result_id),
                        }),
                    });
                    return;
                }

                if pending.is_some() {
                    if let Ok(mut slot) = self.pending_needs_input.lock() {
                        *slot = None;
                    }
                }
                tokio::spawn(complete_invocation(
                    Arc::clone(&self.runtime),
                    Arc::clone(&self.sink),
                    Arc::clone(&self.pending_needs_input),
                    Arc::clone(&self.usage),
                    invocation_id,
                    target,
                ));
            }

            UiToHost::Cancel { invocation_id } => {
                self.runtime.cancel(invocation_id).await;
            }

            UiToHost::SearchPanelClosed => {
                // 记录面板不再可见。
                self.panel_visible.store(false, Ordering::SeqCst);
                // 面板会话结束：清空候选并集，避免下一会话误接受上一会话的候选。
                if let Ok(mut snapshot) = self.routes.lock() {
                    snapshot.clear();
                }
            }

            // Surface 事件转发给运行时；结果作为 SurfaceUpdated 回送 UI，
            // 失败则回送 SurfaceFailed（保留 UI 既有内容）。
            UiToHost::SurfaceEvent { session_id, kind } => {
                match self.runtime.surface_event(session_id, kind).await {
                    Ok(flick_domain::SurfaceReply::Content(content)) => {
                        self.sink.send(HostToUi::SurfaceUpdated {
                            session_id,
                            content,
                        });
                    }
                    Ok(flick_domain::SurfaceReply::Navigate {
                        plugin_id,
                        surface_id,
                        params,
                    }) => {
                        match self
                            .runtime
                            .open_surface_from(Some(session_id), plugin_id.as_str(), &surface_id, &params)
                            .await
                        {
                            Ok(open) => self.sink.send(HostToUi::SurfaceOpened {
                                from_session_id: Some(session_id),
                                surface_id,
                                open,
                            }),
                            Err(message) => self.sink.send(HostToUi::SurfaceFailed {
                                session_id,
                                message,
                            }),
                        }
                    }
                    Err(message) => {
                        self.sink.send(HostToUi::SurfaceFailed {
                            session_id,
                            message,
                        });
                    }
                }
            }
            UiToHost::SurfaceNavigate {
                from_session_id,
                plugin_id,
                surface_id,
                params,
            } => match self
                .runtime
                .open_surface_from(Some(from_session_id), plugin_id.as_str(), &surface_id, &params)
                .await
            {
                Ok(open) => self.sink.send(HostToUi::SurfaceOpened {
                    from_session_id: Some(from_session_id),
                    surface_id,
                    open,
                }),
                Err(message) => self.sink.send(HostToUi::SurfaceFailed {
                    session_id: from_session_id,
                    message,
                }),
            },
            UiToHost::SurfaceBack { from_session_id } => {
                self.sink.send(HostToUi::SurfaceBackRequested { from_session_id });
            }
            // Surface 关闭：通知运行时清理会话，无需回送 UI。
            UiToHost::SurfaceClosed { session_id } => {
                self.runtime.surface_closed(session_id).await;
            }
            // 主题持久化由宿主外壳在投递到协调器之前拦截；协调器不关心主题。
            UiToHost::SetTheme { .. } => {}

            // 主页消息由守护进程的 ui_worker 直接处理，协调器不需要参与；
            // 这里显式列出来保持 match 穷尽。
            UiToHost::HomeRequest { .. }
            | UiToHost::InvokeAction { .. }
            | UiToHost::SetSetting { .. }
            | UiToHost::ResetSetting { .. }
            | UiToHost::ImportTheme { .. }
            | UiToHost::SuspendShortcuts { .. } => {}
        }
    }

    // ── 意图处理（来自 Portal / 外部触发器） ─────────────────

    /// 处理来自 Portal 或其他外部触发器的 `UiIntent`。
    ///
    /// 意图**不是**动作调用。`ShowSearchPanel` 仅发出
    /// 一个 `HostToUi::ShowSearchPanel` 事件 —— 它**不会**调用
    /// `runtime.invoke`。
    pub fn handle_intent(&self, intent: UiIntent) {
        match intent {
            UiIntent::ShowSearchPanel { activation_token } => {
                self.panel_visible.store(true, Ordering::SeqCst);
                self.sink
                    .send(HostToUi::ShowSearchPanel { activation_token });
            }
            UiIntent::ShowHome { tab } => {
                // 托盘「主页」「设置」：先让面板出现，再由外壳切到目标页签。
                self.panel_visible.store(true, Ordering::SeqCst);
                self.sink.send(HostToUi::ShowHome { tab });
            }
            UiIntent::HideSearchPanel => {
                self.panel_visible.store(false, Ordering::SeqCst);
                self.sink.send(HostToUi::HideSearchPanel);
            }
            UiIntent::ToggleSearchPanel => {
                // 快捷键切换：可见则收起、否则唤出。
                self.toggle_search_panel();
            }
        }
    }

    // ── 面板切换 ──────────────────────────────────────────────────────

    /// 在显示与隐藏状态之间切换搜索面板。
    ///
    /// 这是快捷键入口：它会翻转当前的可见状态，并发出相应的
    /// `HostToUi` 事件。它**不会**与运行时交互。
    pub fn toggle_search_panel(&self) {
        let was_visible = self.panel_visible.fetch_xor(true, Ordering::SeqCst);
        if was_visible {
            self.sink.send(HostToUi::HideSearchPanel);
        } else {
            self.sink.send(HostToUi::ShowSearchPanel {
                activation_token: None,
            });
        }
    }
}

/// 在后台完成一次动作调用，并把结果送回 UI。
///
/// 该函数在 `tokio::spawn` 中运行，因此 `handle_ui` 不必等待慢动作完成。
async fn complete_invocation(
    runtime: Arc<dyn RuntimePort>,
    sink: Arc<dyn HostEventSink>,
    pending: Arc<Mutex<Option<InvocationTarget>>>,
    usage: Arc<dyn flick_domain::UsageStore>,
    invocation_id: InvocationId,
    target: InvocationTarget,
) {
    let service = InvocationService::new(runtime);
    let request = InvocationRequest {
        invocation_id,
        target: target.clone(),
        source: InvocationSource::Search,
        deadline: Deadline::from_secs(30),
    };
    let result = service.invoke(request).await;
    let action_id = target.action_id().cloned();
    // 首开与导航走同一个 Host 事件：外壳用同一段 restore_surface 处理。
    if let InvocationResult::SurfaceOpened(open) = result {
        if let Some(action_id) = action_id {
            usage.record_use(&action_id);
        }
        sink.send(HostToUi::SurfaceOpened {
            from_session_id: None,
            surface_id: open.surface_id.clone(),
            open,
        });
        return;
    }
    let outcome = match result {
        InvocationResult::Completed(outcome) => outcome,
        InvocationResult::NeedsInput {
            submit,
            prefill,
            ui,
            ..
        } => {
            if let Ok(mut slot) = pending.lock() {
                *slot = Some(submit);
            }
            ActionOutcome::NeedsInput {
                field: ui.label.clone(),
                label: ui.label,
                placeholder: ui.placeholder,
                prefill,
            }
        }
        InvocationResult::TargetNotFound { target } => {
            ActionOutcome::Error(ActionError::UnknownAction {
                action_id: target
                    .action_id()
                    .map(ActionId::to_string)
                    .unwrap_or_default(),
            })
        }
        InvocationResult::Invalid { message } => {
            ActionOutcome::Error(ActionError::Internal { message })
        }
        InvocationResult::SurfaceOpened(_) => unreachable!("handled above"),
    };
    if let Some(action_id) = action_id {
        if !outcome_is_error(&outcome) {
            usage.record_use(&action_id);
        }
    }
    sink.send(HostToUi::InvocationCompleted {
        invocation_id,
        outcome,
    });
}

/// 判断调用结果是否错误；错误结果不计入使用频率。
fn outcome_is_error(outcome: &ActionOutcome) -> bool {
    matches!(outcome, ActionOutcome::Error(_))
}
