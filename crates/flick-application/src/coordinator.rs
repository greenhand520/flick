//! 应用协调器 —— UI 与 Runtime 之间的中央枢纽。
//!
//! `ApplicationCoordinator` 接收 UI 事件和意图，将工作委托给
//! `RuntimePort`，并通过 `HostEventSink` 发出 `HostToUi` 事件。
//! 它与运行时无关：使用 `async_trait`，不依赖任何特定的异步运行时。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use flick_domain::{
    ActionError, ActionId, ActionOutcome, Deadline, Entry, HostToUi, InputContext,
    InvocationId, InvocationRequest, InvocationResult, InvocationSource, InvocationTarget,
    QueryGeneration, SurfaceEvent, UiIntent, UiToHost,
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
    routes: Arc<Mutex<RouteSnapshot>>,
    panel_visible: AtomicBool,
    /// 使用频率存储（frecency）；与注入 Runtime 的是同一份。
    usage: Arc<dyn flick_domain::UsageStore>,
    /// 缺参动作的待补全目标：面板搜索模式提交时用它重建请求。
    pending_needs_input: Arc<Mutex<Option<flick_domain::InvocationTarget>>>,
}

/// 一条已发出的候选：代次 + 结果行标识 + 该行指向的条目。
#[derive(Debug, Clone)]
struct SnapshotEntry {
    /// 该候选所属的查询代次。
    generation: QueryGeneration,
    /// 结果行的稳定标识（`RouteItem::item_id`）。
    result_id: String,
    /// 该行点击后应执行的条目（记录时不含具体输入）。
    entry: Entry,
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
}

/// 条目是否指向同一实体。
///
/// 记录快照时 `Action`/`Invocation` 条目不带具体输入，UI 提交时会带上真实
/// 输入，因此比较只比「身份」：Action 比 `action_id`，带实例的执行项比
/// `(action_id, item_id)`；Surface 比 `(plugin_id, surface_id)`。
fn same_entry(left: &Entry, right: &Entry) -> bool {
    match (left, right) {
        (Entry::Surface(a), Entry::Surface(b)) => match (a, b) {
            (
                InvocationTarget::Surface {
                    plugin_id: lp,
                    surface_id: ls,
                    ..
                },
                InvocationTarget::Surface {
                    plugin_id: rp,
                    surface_id: rs,
                    ..
                },
            ) => lp == rp && ls == rs,
            _ => false,
        },
        (Entry::Invocation(a), Entry::Invocation(b)) => {
            a.action_id == b.action_id && a.item_id == b.item_id
        }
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
                Some(entry) => {
                    entry.entry = item.entry.clone();
                }
                None => self.entries.push(SnapshotEntry {
                    generation,
                    result_id: item.id.clone(),
                    entry: item.entry.clone(),
                }),
            }
        }
    }

    /// 候选是否属于本会话已发出的集合；未来代次一律拒绝。
    fn contains(&self, generation: QueryGeneration, result_id: &str, entry: &Entry) -> bool {
        if self
            .latest_generation
            .is_some_and(|latest| generation > latest)
        {
            return false;
        }
        self.entries.iter().any(|stored| {
            stored.generation == generation
                && stored.result_id == result_id
                && same_entry(&stored.entry, entry)
        })
    }

    /// 面板会话结束时清空。
    fn clear(&mut self) {
        self.entries.clear();
        self.latest_generation = None;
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
            routes: Arc::new(Mutex::new(RouteSnapshot::default())),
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
                // 动态 Provider（如网页搜索）排在动作结果之前。
                let mut results: Vec<flick_domain::SearchResult> =
                    self.runtime.search_providers(&context).await;
                if !self.query_tracker.is_current(generation) {
                    // 有更新的查询取代了此查询 —— 静默丢弃。
                    return;
                }
                // 协议层统一用 `SearchResult`；`RouteItem` 只是 runtime 内部形态。
                results.extend(action_items.iter().map(project_route_item));
                // 留下快照供后续 `Invoke` 做候选身份校验（§12.2-3）。
                // 快照只记录 action candidates：执行项走 `ExecutionActivated` 分支。
                if let Ok(mut snapshot) = self.routes.lock() {
                    snapshot.record(generation, &results);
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
                let routes = Arc::clone(&self.routes);
                tokio::spawn(async move {
                    let execution_items = runtime.search_invoke(generation, action_input).await;
                    // 只有本代次仍是最新时才发执行结果；被更新查询取代则静默丢弃
                    // （新代次会随后发出自己的 `Routes` + `ExecutionResults`）。
                    if !tracker.is_current(generation) {
                        return;
                    }
                    if !execution_items.is_empty() {
                        let results: Vec<flick_domain::SearchResult> =
                            execution_items.iter().map(project_route_item).collect();
                        // 执行项也要进快照：`ExecutionActivated` 靠它取回该 item 的
                        // 原始 output（最近使用句柄）与标题/图标。仅记录，不影响校验。
                        if let Ok(mut snapshot) = routes.lock() {
                            snapshot.record(generation, &results);
                        }
                        sink.send(HostToUi::ExecutionResults {
                            generation,
                            items: results,
                        });
                    }
                });
            }

            UiToHost::Invoke {
                generation,
                result_id,
                invocation_id,
                entry,
            } => {
                // 候选身份校验：面板结果带代次，需校验其为当前代次且仍在快照
                // 中的候选；主页/最近使用入口 `generation == None`，不做校验。
                // 拒绝也要回 `InvocationCompleted`，否则 UI 会一直停在「调用中」。
                let known = match generation {
                    Some(generation) => self
                        .routes
                        .lock()
                        .map(|snapshot| snapshot.contains(generation, &result_id, &entry))
                        .unwrap_or(false),
                    None => true,
                };
                // 缺参后的重提：目标来自已完成调用的 `NeedsInput.submit`，不在候选快照里。
                let pending = {
                    let guard = self.pending_needs_input.lock().ok();
                    guard
                        .as_ref()
                        .and_then(|slot| slot.as_ref())
                        .filter(|pending| pending.action_id() == entry.action_id())
                        .cloned()
                };
                if !known && pending.is_none() {
                    self.sink.send(HostToUi::InvocationCompleted {
                        invocation_id,
                        plugin_icon: None,
                        outcome: ActionOutcome::Error(ActionError::UnknownAction {
                            action_id: entry
                                .action_id()
                                .map(ActionId::to_string)
                                .unwrap_or(result_id),
                        }),
                    });
                    return;
                }

                if pending.is_some()
                    && let Ok(mut slot) = self.pending_needs_input.lock()
                {
                    *slot = None;
                }
                tokio::spawn(complete_invocation(
                    Arc::clone(&self.runtime),
                    Arc::clone(&self.sink),
                    Arc::clone(&self.pending_needs_input),
                    Arc::clone(&self.usage),
                    invocation_id,
                    entry,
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

            // 插件自绘视图的五个事件收拢在一个变体里，这里逐个转发。
            UiToHost::Surface(event) => match event {
                SurfaceEvent::Navigate {
                    from_session_id,
                    plugin_id,
                    surface_id,
                    params,
                } => {
                    match self
                        .runtime
                        .open_surface_from(
                            Some(from_session_id),
                            plugin_id.as_str(),
                            &surface_id,
                            &params,
                        )
                        .await
                    {
                        Ok(open) => self.sink.send(HostToUi::SurfaceOpened {
                            from_session_id: Some(from_session_id),
                            surface_id: surface_id.clone(),
                            open,
                        }),
                        // 打开失败由运行时发桌面通知；这里只记日志，界面保持当前帧。
                        Err(error) => {
                            tracing::warn!(%error, plugin_id, %surface_id, "surface navigation failed")
                        }
                    }
                }
                SurfaceEvent::Back { from_session_id } => {
                    self.sink.send(HostToUi::SurfaceBackRequested {
                        from_session_id: from_session_id,
                    });
                }
                // 进程外插件的尺寸请求：改窗口是外壳的事，协调器只转发。
                SurfaceEvent::Resized { session_id, size } => {
                    self.sink.send(HostToUi::SurfaceResized {
                        session_id: session_id,
                        size: size,
                    });
                }
                // Surface 关闭：通知运行时清理会话，无需回送 UI。
                SurfaceEvent::Closed { session_id } => {
                    self.runtime.surface_closed(session_id).await;
                }
                // 桌面通知由守护进程的 ui_worker 直接转交系统通知服务。
                SurfaceEvent::Notice { .. } => {}
            },
            // 顶层打开一个 Surface（如设置页「打开设置界面」）：无来源会话。
            UiToHost::OpenSurface {
                plugin_id,
                surface_id,
                params,
            } => {
                match self
                    .runtime
                    .open_surface(plugin_id.as_str(), &surface_id, &params)
                    .await
                {
                    Ok(open) => self.sink.send(HostToUi::SurfaceOpened {
                        from_session_id: None,
                        surface_id,
                        open,
                    }),
                    // 打开失败由运行时发桌面通知；这里只记日志。
                    Err(error) => tracing::warn!(%error, plugin_id, %surface_id, "surface open failed"),
                }
            }
            // 主题持久化由宿主外壳在投递到协调器之前拦截；协调器不关心主题。
            UiToHost::SetTheme { .. } => {}

            // 「Surface 找不到」同样由守护进程 ui_worker 转成桌面通知。
            UiToHost::SurfaceNotFound { .. } => {}

            // 主页消息由守护进程的 ui_worker 直接处理，协调器不需要参与；
            // 这里显式列出来保持 match 穷尽。
            UiToHost::HomeRequest { .. }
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
    entry: Entry,
) {
    let service = InvocationService::new(Arc::clone(&runtime));
    // 记录使用所需信息在转换目标前先取好（`Entry::into_target` 会消费 entry）。
    let record = UsageRecordInfo::from_entry(&entry);
    let target = entry.into_target();
    let request = InvocationRequest {
        invocation_id,
        target: target.clone(),
        source: InvocationSource::Search,
        deadline: Deadline::from_secs(30),
    };
    let result = service.invoke(request).await;
    let action_id = target.action_id().cloned();
    // 图标不走 ActionOutcome：宿主按插件注册信息渲染，一次性查好。
    let plugin_icon = match action_id.as_ref() {
        Some(action_id) => runtime.plugin_icon(action_id).await,
        None => None,
    };
    // 首开与导航走同一个 Host 事件：外壳用同一段 restore_surface 处理。
    if let InvocationResult::SurfaceOpened(open) = result {
        record_entry_use(&runtime, &usage, &record).await;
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
    if !outcome_is_error(&outcome) {
        record_entry_use(&runtime, &usage, &record).await;
    }
    sink.send(HostToUi::InvocationCompleted {
        invocation_id,
        plugin_icon,
        outcome,
    });
}

/// 判断调用结果是否错误；错误结果不计入使用频率。
fn outcome_is_error(outcome: &ActionOutcome) -> bool {
    matches!(outcome, ActionOutcome::Error(_))
}

/// 记录一次使用所需的条目/展示信息；在 `Entry` 被消费成目标前先提取。
struct UsageRecordInfo {
    /// 动作 id。
    action_id: ActionId,
    /// 实例 item id；普通动作为空串。
    item_id: String,
    /// 展示覆盖（标题/图标/插件信息），来自 `EntryDisplay`。
    display: Option<flick_domain::EntryDisplay>,
    /// 绑定输入序列化成的句柄（带 item 的执行项才有，供重执行）。
    handle: Option<String>,
}

impl UsageRecordInfo {
    fn from_entry(entry: &Entry) -> Self {
        match entry {
            Entry::Invocation(inv) => UsageRecordInfo {
                action_id: inv.action_id.clone(),
                item_id: inv.item_id.clone(),
                display: Some(
                    inv.display
                        .clone()
                        .unwrap_or_else(|| flick_domain::EntryDisplay {
                            title: String::new(),
                            subtitle: None,
                            icon: None,
                            badge: None,
                            plugin_id: None,
                            plugin_name: None,
                        }),
                )
                .filter(|_| inv.has_item()),
                handle: if inv.has_item() {
                    serde_json::to_string(&inv.input).ok()
                } else {
                    None
                },
            },
            // Surface 目标不属于「动作使用」，不记最近使用。
            Entry::Surface(target) => UsageRecordInfo {
                action_id: target
                    .action_id()
                    .cloned()
                    .unwrap_or_else(|| ActionId::from_static("")),
                item_id: String::new(),
                display: None,
                handle: None,
            },
        }
    }
}

/// 记录一次使用：带实例 item 的结果按 `(action_id, item_id)` 记并携带展示覆盖
/// 与句柄；普通动作按 `action_id` 记，且仅当其可见性为 `Public`。
///
/// provider 结果（带 item）即使父动作是 `Internal` 也记录——用户点过的是具体
/// 结果，而非内部动作本身。
async fn record_entry_use(
    runtime: &Arc<dyn RuntimePort>,
    usage: &Arc<dyn flick_domain::UsageStore>,
    info: &UsageRecordInfo,
) {
    if info.action_id.as_str().is_empty() {
        return;
    }
    if !info.item_id.is_empty() {
        let display = flick_domain::UsageDisplay {
            item_id: info.item_id.clone(),
            handle: info.handle.clone(),
            title: info.display.as_ref().and_then(|d| non_empty(&d.title)),
            icon: info
                .display
                .as_ref()
                .and_then(|d| d.icon.as_ref())
                .map(icon_to_string),
            plugin_id: info.display.as_ref().and_then(|d| d.plugin_id.clone()),
            plugin_name: info.display.as_ref().and_then(|d| d.plugin_name.clone()),
        };
        usage.record_use_with_display(&info.action_id, display);
        return;
    }
    if matches!(
        runtime.action_visibility(&info.action_id).await,
        Some(flick_domain::ActionVisibility::Public)
    ) {
        usage.record_use(&info.action_id);
    }
}

/// 空串转 `None`。
fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

/// 图标引用转字符串（SVG 或路径）。
fn icon_to_string(icon: &flick_domain::IconRef) -> String {
    match icon {
        flick_domain::IconRef::Svg(svg) => svg.clone(),
        flick_domain::IconRef::Path(path) => path.clone(),
    }
}
