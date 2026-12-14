//! `ApplicationCoordinator` 的集成测试。
//!
//! 每个测试都用伪造的 Runtime 和 Sink 实现构建协调器，
//! 并端到端验证消息流程。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use flick_application::{ApplicationCoordinator, HostEventSink, RuntimePort};
use flick_domain::*;

/// 构造文本查询消息，减少协议字段变化对测试的重复修改。
fn text_query(generation: QueryGeneration, text: &str) -> UiToHost {
    UiToHost::QueryChanged {
        generation,
        input: SearchInputSnapshot::text(text, InputSource::Manual),
    }
}

// ─── 伪造实现 ───────────────────────────────────────────────────────────────────

/// 具有可配置响应的伪造 `RuntimePort`。
struct FakeRuntime {
    /// 从查询文本到（路由、模拟延迟）的映射。
    route_responses: tokio::sync::Mutex<HashMap<String, (Vec<RouteItem>, Duration)>>,
    /// `invoke` 返回的结果。
    invoke_outcome: Mutex<InvokeOutcome>,
    /// `invoke` 的模拟耗时。
    invoke_delay: Duration,
    /// 记录每一次 `invoke` 调用以供断言。
    invocations: Arc<Mutex<Vec<ActionRequest>>>,
    /// 记录每一次 `cancel` 调用以供断言。
    cancellations: Arc<Mutex<Vec<InvocationId>>>,
    /// `open_surface` 的返回值。
    open_surface_result: Mutex<Result<SurfaceOpen, String>>,
    /// 记录每一次 `surface_closed` 调用。
    surface_closed: Arc<Mutex<Vec<SurfaceSessionId>>>,
    /// 记录每一次 `open_surface_from` 的来源参数。
    open_surface_origins: Arc<Mutex<Vec<Option<SurfaceSessionId>>>>,
    /// 动作可见性映射；缺省视为 `Public`。
    visibility: Mutex<HashMap<String, flick_domain::ActionVisibility>>,
}

impl FakeRuntime {
    fn new() -> Self {
        Self {
            route_responses: tokio::sync::Mutex::new(HashMap::new()),
            invoke_outcome: Mutex::new(InvokeOutcome::Completed(ActionOutcome::Notice {
                message: "ok".into(),
            })),
            invoke_delay: Duration::ZERO,
            invocations: Arc::new(Mutex::new(Vec::new())),
            cancellations: Arc::new(Mutex::new(Vec::new())),
            open_surface_result: Mutex::new(Ok(SurfaceOpen {
                surface_id: "demo.surface".into(),
                session_id: SurfaceSessionId::new(),
                needs_search: false,
                plugin_id: None,
                params: BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
                geometry: None,
                footer: false,
                rendered_by_plugin: false,
            })),
            surface_closed: Arc::new(Mutex::new(Vec::new())),
            open_surface_origins: Arc::new(Mutex::new(Vec::new())),
            visibility: Mutex::new(HashMap::new()),
        }
    }

    fn with_slow_invoke(delay: Duration) -> Self {
        let runtime = Self::new();
        let mut runtime = runtime;
        runtime.invoke_delay = delay;
        runtime
    }

    fn with_routes(routes: HashMap<String, (Vec<RouteItem>, Duration)>) -> Self {
        let s = Self::new();
        // 将路由存入一个临时变量，随后换入
        // 由于刚刚创建了该结构体，使用 try_lock
        *s.route_responses.try_lock().unwrap() = routes;
        s
    }
}

#[async_trait]
impl RuntimePort for FakeRuntime {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn route(&self, query: &str, _input_kind: InputType) -> Vec<RouteItem> {
        // 在休眠前将数据从锁中克隆出来。
        let result = {
            let map = self.route_responses.lock().await;
            map.get(query).cloned()
        };
        match result {
            Some((items, delay)) => {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                items
            }
            None => vec![],
        }
    }

    async fn search_providers(&self, _context: &InputContext) -> Vec<SearchResult> {
        Vec::new()
    }

    async fn invoke(&self, request: ActionRequest) -> InvokeOutcome {
        self.invocations.lock().unwrap().push(request);
        if !self.invoke_delay.is_zero() {
            tokio::time::sleep(self.invoke_delay).await;
        }
        self.invoke_outcome.lock().unwrap().clone()
    }

    async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.cancellations.lock().unwrap().push(invocation_id);
        true
    }

    async fn open_surface(
        &self,
        _plugin_id: &str,
        _surface_id: &str,
        _params: &BTreeMap<String, String>,
    ) -> Result<SurfaceOpen, String> {
        self.open_surface_result.lock().unwrap().clone()
    }

    async fn open_surface_from(
        &self,
        origin: Option<SurfaceSessionId>,
        plugin_id: &str,
        surface_id: &str,
        params: &BTreeMap<String, String>,
    ) -> Result<SurfaceOpen, String> {
        self.open_surface_origins.lock().unwrap().push(origin);
        self.open_surface(plugin_id, surface_id, params).await
    }

    async fn surface_closed(&self, session: SurfaceSessionId) {
        self.surface_closed.lock().unwrap().push(session);
    }

    async fn action_visibility(
        &self,
        action_id: &ActionId,
    ) -> Option<flick_domain::ActionVisibility> {
        self.visibility
            .lock()
            .unwrap()
            .get(action_id.as_str())
            .copied()
            .or(Some(flick_domain::ActionVisibility::Public))
    }
}

/// 收集所发出事件的伪造 `HostEventSink`。
struct FakeSink {
    events: Arc<Mutex<Vec<HostToUi>>>,
}

impl FakeSink {
    fn new() -> (Self, Arc<Mutex<Vec<HostToUi>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                events: events.clone(),
            },
            events,
        )
    }
}

impl HostEventSink for FakeSink {
    fn send(&self, event: HostToUi) {
        self.events.lock().unwrap().push(event);
    }
}

// ─── 辅助函数 ─────────────────────────────────────────────────────────────────

fn make_route_item(id: &str, title: &str, score: f64) -> RouteItem {
    RouteItem::action(ActionId::new(id).unwrap(), title, score)
}

/// 轮询等待事件数量达到 `n`（最多 2s），否则 panic。
async fn wait_events(events: &Arc<Mutex<Vec<HostToUi>>>, n: usize) {
    for _ in 0..200 {
        if events.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "timeout waiting for {n} events, got {}",
        events.lock().unwrap().len()
    );
}

/// 取事件快照（无内容过滤；保留以对齐既有测试命名）。
fn content_events(events: &Arc<Mutex<Vec<HostToUi>>>) -> Vec<HostToUi> {
    events.lock().unwrap().clone()
}

// ─── 测试 ───────────────────────────────────────────────────────────────────

/// 两个查询被并发发送。第一个（较慢）查询的结果必须被丢弃，
/// 因为第二个（较快）查询取代了它。
#[tokio::test]
async fn newer_query_generation_wins_when_results_complete_out_of_order() {
    let gen1 = QueryGeneration::INITIAL;
    let gen2 = gen1.next();

    let mut routes = HashMap::new();
    routes.insert(
        "first".into(),
        (
            vec![make_route_item("id_a", "A", 1.0)],
            Duration::from_millis(200),
        ),
    );
    routes.insert(
        "second".into(),
        (vec![make_route_item("id_b", "B", 1.0)], Duration::ZERO),
    );

    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let (sink, events) = FakeSink::new();
    let coord = Arc::new(ApplicationCoordinator::new(runtime, Arc::new(sink)));

    // 先生成较慢的查询任务。
    let c1 = coord.clone();
    let h1 = tokio::spawn(async move {
        c1.handle_ui(text_query(gen1, "first")).await;
    });

    // 给 gen1 时间执行 set_current 并启动其慢速路由。
    tokio::time::sleep(Duration::from_millis(20)).await;

    // 现在生成较快的查询任务。
    let c2 = coord.clone();
    let h2 = tokio::spawn(async move {
        c2.handle_ui(text_query(gen2, "second")).await;
    });

    let _ = tokio::join!(h1, h2);

    let emitted = events.lock().unwrap();
    // 两阶段后 `Routes` 仍然在 `route_input` 返回时立刻发出，因此
    // gen1 的慢路由不会产出任何事件，只有 gen2 的 `Routes` 会出现。
    let routes: Vec<&HostToUi> = emitted
        .iter()
        .filter(|event| matches!(event, HostToUi::Routes { .. }))
        .collect();
    assert_eq!(
        routes.len(),
        1,
        "only the newer generation should emit routes"
    );
    match routes[0] {
        HostToUi::Routes { generation, items } => {
            assert_eq!(*generation, gen2);
            assert_eq!(items.len(), 1);
            assert_eq!(
                items[0].entry.action_id().map(ActionId::as_str),
                Some("id_b")
            );
        }
        other => panic!("expected Routes, got {other:?}"),
    }
    // gen1 不得留下任何执行结果。
    assert!(
        !emitted.iter().any(|event| matches!(
            event,
            HostToUi::ExecutionResults { generation, .. } if *generation == gen1
        )),
        "stale generation must not emit ExecutionResults"
    );
}

/// 慢动作不得阻塞 `handle_ui`；完成事件稍后异步送达。
#[tokio::test]
async fn slow_invoke_returns_before_completion_and_then_completes() {
    let action_id = ActionId::from_static("test.action.v1.slow");
    let mut routes = HashMap::new();
    routes.insert(
        "slow".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Slow", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_slow_invoke(Duration::from_millis(300)));
    *runtime.route_responses.lock().await = routes;
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::Completed(ActionOutcome::Notice { message: "ok".into() });
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "slow"))
        .await;
    let before = Instant::now();
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id, ActionInput::plain_text("slow")),
        })
        .await;
    assert!(
        before.elapsed() < Duration::from_millis(150),
        "handle_ui 必须立即返回，实际耗时 {:?}",
        before.elapsed()
    );
    wait_events(&events, 2).await;
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, HostToUi::InvocationCompleted { .. })),
        "完成事件必须最终送达"
    );
}
/// 来自 UI 的 `Invoke` 必须使用 `Caller::ui("search-panel")`，并且
/// `InvocationCompleted` 事件必须被转发到接收器。
#[tokio::test]
async fn invoke_from_ui_uses_ui_caller_and_forwards_completion() {
    let inv_id = InvocationId::new();
    let action_id = ActionId::from_static("test.action.v1.run");
    let expected_outcome = ActionOutcome::Notice {
        message: "done".into(),
    };

    // 候选身份校验要求先有当前代次的结果集。
    let mut routes = HashMap::new();
    routes.insert(
        "hello".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Run", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::Completed(expected_outcome.clone());
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;

    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: inv_id,
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("hello")),
        })
        .await;
    wait_events(&events, 2).await;

    // 验证运行时收到了正确的请求。
    {
        let invocs = invocations.lock().unwrap();
        assert_eq!(invocs.len(), 1);
        assert_eq!(invocs[0].source, flick_domain::ActionSource::Ui);
        assert_eq!(invocs[0].invocation_id, inv_id);
        assert_eq!(invocs[0].action_id, action_id);
        assert_eq!(invocs[0].input.text, "hello");
    }

    // 验证完成事件已被转发（第一条是 Routes，落定信号不含内容已剔除）。
    {
        let emitted = content_events(&events);
        assert_eq!(emitted.len(), 2, "Routes then InvocationCompleted");
        match &emitted[1] {
            HostToUi::InvocationCompleted {
                invocation_id,
                outcome,
                ..
            } => {
                assert_eq!(*invocation_id, inv_id);
                assert_eq!(format!("{outcome:?}"), format!("{expected_outcome:?}"));
            }
            other => panic!("expected InvocationCompleted, got {other:?}"),
        }
    }
}

/// 成功调用后应记录一次使用（frecency）；错误结果不应记录。
#[tokio::test]
async fn successful_invoke_records_usage_and_error_does_not() {
    let action_id = ActionId::from_static("test.action.v1.run");
    let mut routes = HashMap::new();
    routes.insert(
        "hello".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Run", 1.0)],
            Duration::ZERO,
        ),
    );

    // 情况一：成功（Notice）。
    let runtime = Arc::new(FakeRuntime::with_routes(routes.clone()));
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let usage = coord.usage_store();
    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("hello")),
        })
        .await;
    wait_events(&events, 2).await;
    assert!(
        usage.frecency_boost(&action_id) > 0.0,
        "成功调用应记录一次使用"
    );

    // 情况二：失败（Error）不应记录。
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::Completed(ActionOutcome::Error(ActionError::DeadlineExceeded));
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let usage = coord.usage_store();
    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("hello")),
        })
        .await;
    wait_events(&events, 2).await;
    assert_eq!(
        usage.frecency_boost(&action_id),
        0.0,
        "错误结果不应记录使用"
    );
}

/// Internal 动作即使成功也不记录使用（不进入最近使用）。
#[tokio::test]
async fn internal_action_success_does_not_record_usage() {
    let action_id = ActionId::from_static("test.action.v1.internal");
    let mut routes = HashMap::new();
    routes.insert(
        "hello".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Internal", 1.0)],
            Duration::ZERO,
        ),
    );

    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    runtime
        .visibility
        .lock()
        .unwrap()
        .insert(action_id.as_str().to_string(), flick_domain::ActionVisibility::Internal);
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let usage = coord.usage_store();
    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("hello")),
        })
        .await;
    wait_events(&events, 2).await;
    assert_eq!(
        usage.frecency_boost(&action_id),
        0.0,
        "Internal 动作成功也不应记录使用"
    );
}

/// 没有当前路由快照时（例如 UI 直接构造 Invoke），宿主必须拒绝。
#[tokio::test]
async fn invoke_action_opening_surface_emits_surface_opened() {
    let inv_id = InvocationId::new();
    let action_id = ActionId::from_static("test.action.v1.open");
    let session = SurfaceSessionId::new();

    let mut routes = HashMap::new();
    routes.insert(
        "open".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Open", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::SurfaceOpened(SurfaceOpen {
        surface_id: "demo.detail".into(),
        session_id: session,
        needs_search: true,
        plugin_id: Some("demo".into()),
        params: BTreeMap::new(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        geometry: None,
        footer: false,
        rendered_by_plugin: false,
    });
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "open"))
        .await;
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: format!("action:{action_id}"),
            invocation_id: inv_id,
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("open")),
        })
        .await;
    wait_events(&events, 2).await;

    let emitted = content_events(&events);
    assert_eq!(emitted.len(), 2, "Routes then SurfaceOpened");
    match &emitted[1] {
        HostToUi::SurfaceOpened {
            from_session_id,
            surface_id,
            open,
        } => {
            assert_eq!(*from_session_id, None);
            assert_eq!(surface_id, "demo.detail");
            assert_eq!(open.session_id, session);
            assert!(open.needs_search);
        }
        other => panic!("expected SurfaceOpened, got {other:?}"),
    }
}

#[tokio::test]
async fn invoke_without_current_routes_is_rejected() {
    let inv_id = InvocationId::new();
    let runtime = Arc::new(FakeRuntime::new());
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "action:test.action.v1.run".into(),
            invocation_id: inv_id,
            entry: Entry::action_with_input(ActionId::from_static("test.action.v1.run"), ActionInput::plain_text("hello")),
        })
        .await;

    assert!(
        invocations.lock().unwrap().is_empty(),
        "runtime must not be invoked"
    );
    let emitted = events.lock().unwrap();
    match emitted.as_slice() {
        [
            HostToUi::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::Error(ActionError::UnknownAction { .. }),
                ..
            },
        ] => assert_eq!(*invocation_id, inv_id),
        other => panic!("expected rejection completion, got {other:?}"),
    }
}

/// 宿主从未发出过的「未来代次」必须被拒绝（UI 不可能持有）。
#[tokio::test]
async fn invoke_with_future_generation_is_rejected() {
    let action_id = ActionId::from_static("test.action.v1.run");
    let mut routes = HashMap::new();
    routes.insert(
        "hello".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Run", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;
    let newer = QueryGeneration::INITIAL.next();
    coord.handle_ui(text_query(newer, "hello")).await;

    // 宿主只见过 INITIAL 与 INITIAL.next()，INITIAL.next().next() 是未来代次。
    let future = QueryGeneration::INITIAL.next().next();
    let inv_id = InvocationId::new();
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(future),
            result_id: format!("action:{action_id}"),
            invocation_id: inv_id,
            entry: Entry::action_with_input(action_id, ActionInput::plain_text("hello")),
        })
        .await;

    assert!(invocations.lock().unwrap().is_empty());
    let emitted = events.lock().unwrap();
    assert!(matches!(
        emitted.last(),
        Some(HostToUi::InvocationCompleted {
            outcome: ActionOutcome::Error(ActionError::UnknownAction { .. }),
            ..
        })
    ));
}

/// 结果集按整批替换：提交「上一代遗留、不在最新批」的候选必须被拒绝。
#[tokio::test]
async fn invoke_with_older_generation_candidate_is_rejected() {
    let action_a = ActionId::from_static("test.action.v1.first");
    let action_b = ActionId::from_static("test.action.v1.second");
    let mut routes = HashMap::new();
    routes.insert(
        "first".to_string(),
        (
            vec![RouteItem::action(action_a.clone(), "First", 1.0)],
            Duration::ZERO,
        ),
    );
    // 第二批不含 A，只有 B。
    routes.insert(
        "second".to_string(),
        (
            vec![RouteItem::action(action_b.clone(), "Second", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    let gen_a = QueryGeneration::INITIAL;
    let gen_b = gen_a.next();
    coord.handle_ui(text_query(gen_a, "first")).await;
    coord.handle_ui(text_query(gen_b, "second")).await;

    // A 属于旧代次、已被最新一批整批替换，不应再被接受。
    let inv_id = InvocationId::new();
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(gen_b),
            result_id: format!("action:{action_a}"),
            invocation_id: inv_id,
            entry: Entry::action_with_input(action_a.clone(), ActionInput::plain_text("first")),
        })
        .await;

    // 被拒绝：运行时不应收到调用，且回送 UnknownAction。
    assert!(
        invocations.lock().unwrap().is_empty(),
        "stale candidate must not reach runtime"
    );
    let emitted = events.lock().unwrap();
    assert!(
        matches!(
            emitted.last(),
            Some(HostToUi::InvocationCompleted {
                outcome: ActionOutcome::Error(ActionError::UnknownAction { .. }),
                ..
            })
        ),
        "stale invocation must report UnknownAction, got {:?}",
        emitted.last()
    );
}

/// 代次正确但候选不在当前结果集里的也必须被拒绝。
#[tokio::test]
async fn invoke_with_unknown_item_id_is_rejected() {
    let action_id = ActionId::from_static("test.action.v1.run");
    let mut routes = HashMap::new();
    routes.insert(
        "hello".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "Run", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "hello"))
        .await;

    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "action:not.in.routes".into(),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id, ActionInput::plain_text("hello")),
        })
        .await;

    assert!(invocations.lock().unwrap().is_empty());
    let emitted = events.lock().unwrap();
    assert!(matches!(
        emitted.last(),
        Some(HostToUi::InvocationCompleted {
            outcome: ActionOutcome::Error(ActionError::UnknownAction { .. }),
            ..
        })
    ));
}

/// 来自 Portal 的 `ShowSearchPanel` 意图必须发出相应的
/// `HostToUi` 事件，**而不**调用运行时。
#[test]
fn portal_show_search_emits_host_to_ui_without_invoking_runtime() {
    let runtime = Arc::new(FakeRuntime::new());
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord.handle_intent(UiIntent::ShowSearchPanel {
        activation_token: Some("portal-token-42".into()),
    });

    // 事件应按所提供的原样发出。
    {
        let emitted = events.lock().unwrap();
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            HostToUi::ShowSearchPanel { activation_token } => {
                assert_eq!(activation_token.as_deref(), Some("portal-token-42"));
            }
            other => panic!("expected ShowSearchPanel, got {other:?}"),
        }
    }

    // 运行时必须未被触碰。
    assert!(invocations.lock().unwrap().is_empty());
}

/// 托盘「主页」「设置」走 `ShowHome`：发出带页签的事件，且不触碰运行时。
#[test]
fn show_home_intent_emits_host_event_without_invoking_runtime() {
    let runtime = Arc::new(FakeRuntime::new());
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord.handle_intent(UiIntent::ShowHome {
        tab: flick_domain::HomeTab::Preferences,
    });

    {
        let emitted = events.lock().unwrap();
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            HostToUi::ShowHome { tab } => {
                assert_eq!(*tab, flick_domain::HomeTab::Preferences);
            }
            other => panic!("expected ShowHome, got {other:?}"),
        }
    }
    assert!(invocations.lock().unwrap().is_empty());
}

/// 连续两次切换必须依次发出 Show 和 Hide，且运行时
/// 必须保持未被触碰。
#[test]
fn toggle_emits_show_then_hide_without_stopping_runtime() {
    let runtime = Arc::new(FakeRuntime::new());
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    // 第一次切换：面板原本隐藏 → 显示。
    coord.toggle_search_panel();
    {
        let emitted = events.lock().unwrap();
        assert_eq!(emitted.len(), 1, "first toggle should emit 1 event");
        match &emitted[0] {
            HostToUi::ShowSearchPanel { activation_token } => {
                assert!(
                    activation_token.is_none(),
                    "toggle should not carry an activation token"
                );
            }
            other => panic!("expected ShowSearchPanel, got {other:?}"),
        }
    }

    // 第二次切换：面板原本显示 → 隐藏。
    coord.toggle_search_panel();
    {
        let emitted = events.lock().unwrap();
        assert_eq!(emitted.len(), 2, "two toggles should emit 2 events");
        match &emitted[1] {
            HostToUi::HideSearchPanel => {}
            other => panic!("expected HideSearchPanel, got {other:?}"),
        }
    }

    // 运行时未被触碰。
    assert!(invocations.lock().unwrap().is_empty());
}

// ─── Surface 导航测试 ───────────────────────────────────────────────────────

#[tokio::test]
async fn surface_navigate_opens_target_and_returns_surface_opened() {
    let runtime = Arc::new(FakeRuntime::new());
    let (sink, events) = FakeSink::new();
    let coordinator = ApplicationCoordinator::new(runtime.clone(), Arc::new(sink));
    let source = SurfaceSessionId::new();
    coordinator
        .handle_ui(UiToHost::Surface(SurfaceEvent::Navigate {
            from_session_id: source,
            plugin_id: "demo.plugin".into(),
            surface_id: "detail".into(),
            params: [("id".into(), "42".into())].into_iter().collect(),
        }))
        .await;
    let emitted = events.lock().unwrap();
    assert_eq!(emitted.len(), 1);
    match &emitted[0] {
        HostToUi::SurfaceOpened {
            from_session_id,
            surface_id,
            open,
        } => {
            assert_eq!(*from_session_id, Some(source));
            assert_eq!(surface_id, "detail");
            assert!(!open.needs_search);
        }
        other => panic!("expected SurfaceOpened, got {other:?}"),
    }
    assert_eq!(
        *runtime.open_surface_origins.lock().unwrap(),
        vec![Some(source)],
        "导航必须把来源会话传给 open_surface_from"
    );
}

#[tokio::test]
async fn open_surface_opens_top_level_and_returns_surface_opened_without_source() {
    let runtime = Arc::new(FakeRuntime::new());
    let (sink, events) = FakeSink::new();
    let coordinator = ApplicationCoordinator::new(runtime.clone(), Arc::new(sink));
    coordinator
        .handle_ui(UiToHost::OpenSurface {
            plugin_id: "demo.plugin".into(),
            surface_id: "settings".into(),
            params: BTreeMap::new(),
        })
        .await;
    let emitted = events.lock().unwrap();
    assert_eq!(emitted.len(), 1);
    match &emitted[0] {
        HostToUi::SurfaceOpened {
            from_session_id,
            surface_id,
            ..
        } => {
            assert_eq!(*from_session_id, None, "顶层打开无来源会话");
            assert_eq!(surface_id, "settings");
        }
        other => panic!("expected SurfaceOpened, got {other:?}"),
    }
    // 顶层打开走 open_surface（非 open_surface_from），不应记录来源。
    assert!(runtime.open_surface_origins.lock().unwrap().is_empty());
}

#[tokio::test]
async fn surface_back_emits_back_requested() {
    let runtime = Arc::new(FakeRuntime::new());
    let (sink, events) = FakeSink::new();
    let coordinator = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let from = SurfaceSessionId::new();
    coordinator
        .handle_ui(UiToHost::Surface(SurfaceEvent::Back {
            from_session_id: from,
        }))
        .await;
    let emitted = events.lock().unwrap();
    assert_eq!(emitted.len(), 1);
    assert!(matches!(
        emitted[0],
        HostToUi::SurfaceBackRequested { from_session_id } if from_session_id == from
    ));
}

#[tokio::test]
async fn surface_closed_forwards_to_runtime_without_emitting() {
    let runtime = Arc::new(FakeRuntime::new());
    let session = SurfaceSessionId::new();
    let closed = runtime.surface_closed.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(UiToHost::Surface(SurfaceEvent::Closed {
            session_id: session,
        }))
        .await;

    assert_eq!(*closed.lock().unwrap(), vec![session]);
    assert!(events.lock().unwrap().is_empty());
}

// ─── 搜索阶段 Execution 项 ─────────────────────────────────────────────

/// `ExecutionRuntime` 记录的调用参数：`(动作 ID, 输入文本, 事件种类, 输入载荷)`。
type ExecutionCalls = Arc<Mutex<Vec<(ActionId, ActionInput)>>>;

/// 同时提供普通路由与搜索阶段执行结果的伪造 Runtime。
struct ExecutionRuntime {
    parent: ActionId,
    execution: RouteItem,
    calls: ExecutionCalls,
}

impl ExecutionRuntime {
    fn new() -> Self {
        let parent = ActionId::from_static("flick.builtin.apps.search");
        // output 即绑定输入（会被投影成 EntryInvocation.input）；这里用默认输入，
        // 重执行时附件由面板当前输入覆盖（见下）。
        let item = ExecutionItem {
            item_id: "app:firefox".into(),
            parent_action_id: parent.clone(),
            invocation_id: InvocationId::new(),
            title: "Firefox".into(),
            subtitle: Some("firefox".into()),
            icon: None,
            badge: None,
            output: serde_json::to_value(ActionInput::none()).unwrap(),
        };
        Self {
            parent: parent.clone(),
            execution: RouteItem::execution(item, 0.0),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

#[async_trait]
impl RuntimePort for ExecutionRuntime {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn route(&self, _query: &str, _input_kind: InputType) -> Vec<RouteItem> {
        vec![RouteItem::action(self.parent.clone(), "应用搜索", 1.0)]
    }

    async fn search_invoke(
        &self,
        _generation: QueryGeneration,
        _input: ActionInput,
    ) -> Vec<RouteItem> {
        vec![self.execution.clone()]
    }

    async fn invoke(&self, request: ActionRequest) -> InvokeOutcome {
        self.calls
            .lock()
            .unwrap()
            .push((request.action_id.clone(), request.input.clone()));
        InvokeOutcome::Completed(ActionOutcome::Notice {
            message: "已启动 Firefox".into(),
        })
    }

    async fn cancel(&self, _invocation_id: InvocationId) -> bool {
        false
    }

    async fn surface_closed(&self, _session: SurfaceSessionId) {}
}

/// 同一代次内必须先发 `Routes`（只含 action candidates），再补发
/// `ExecutionResults`（执行项），两者代次相同；执行项自带 `Entry`。
#[tokio::test]
async fn coordinator_emits_routes_then_execution_results() {
    let runtime = Arc::new(ExecutionRuntime::new());
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "fire"))
        .await;

    wait_events(&events, 2).await;

    let emitted = events.lock().unwrap().clone();
    assert_eq!(emitted.len(), 2, "Routes then ExecutionResults");
    match &emitted[0] {
        HostToUi::Routes { generation, items } => {
            assert_eq!(*generation, QueryGeneration::INITIAL);
            assert_eq!(items.len(), 1, "Routes must only carry action candidates");
            assert!(
                !matches!(&items[0].entry, Entry::Invocation(inv) if inv.has_item()),
                "Routes 只含普通候选"
            );
        }
        other => panic!("expected Routes, got {other:?}"),
    }
    match &emitted[1] {
        HostToUi::ExecutionResults { generation, items } => {
            assert_eq!(*generation, QueryGeneration::INITIAL);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].title, "Firefox");
            let Entry::Invocation(inv) = &items[0].entry else {
                panic!("执行批次必须带 Invocation 条目");
            };
            assert_eq!(inv.item_id, "app:firefox");
        }
        other => panic!("expected ExecutionResults, got {other:?}"),
    }
}

/// 执行项（provider 结果）经统一 `Invoke{entry}` 到达运行时，输入被携带，
/// 成功后回 `InvocationCompleted`。
#[tokio::test]
async fn execution_item_invoked_through_unified_entry() {
    let runtime = Arc::new(ExecutionRuntime::new());
    let calls = runtime.calls.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let invocation_id = InvocationId::new();

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "fire"))
        .await;
    wait_events(&events, 2).await;
    // 取回执行项条目，模拟 UI 点击。
    let entry = {
        let emitted = events.lock().unwrap().clone();
        match &emitted[1] {
            HostToUi::ExecutionResults { items, .. } => items[0].entry.clone(),
            other => panic!("expected ExecutionResults, got {other:?}"),
        }
    };
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "app:firefox".into(),
            invocation_id,
            entry,
        })
        .await;
    wait_events(&events, 3).await;

    assert_eq!(
        *calls.lock().unwrap(),
        vec![(
            ActionId::from_static("flick.builtin.apps.search"),
            ActionInput::none(),
        )]
    );
    let emitted = events.lock().unwrap();
    match emitted.last().expect("completion event") {
        HostToUi::InvocationCompleted {
            invocation_id: got,
            outcome: ActionOutcome::Notice { message },
            ..
        } => {
            assert_eq!(*got, invocation_id);
            assert!(message.contains("Firefox"));
        }
        other => panic!("expected InvocationCompleted, got {other:?}"),
    }
}

/// 执行项条目携带附件输入（来自 provider 投影的绑定 input）时，重执行带上该输入。
#[tokio::test]
async fn execution_item_invokes_with_its_bound_attachment() {
    let runtime = Arc::new(ExecutionRuntime::new());
    let calls = runtime.calls.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let file = FileInput {
        uri: "file:///tmp/a.txt".into(),
        display_name: "a.txt".into(),
        extension: Some("txt".into()),
        is_dir: false,
        mime: Some("text/plain".into()),
    };
    // 执行项条目自带带附件输入，模拟 provider 已把附件绑进条目。
    let mut bound = ActionInput::none();
    bound.files = vec![file.clone()];
    let entry = Entry::Invocation(InvocationEntry_for_test(
        ActionId::from_static("flick.builtin.apps.search"),
        "app:firefox",
        bound,
    ));
    coord
        .handle_ui(UiToHost::Invoke {
            generation: None,
            result_id: String::new(),
            invocation_id: InvocationId::new(),
            entry,
        })
        .await;
    wait_events(&events, 1).await;

    let recorded = calls.lock().unwrap();
    let (_, input) = recorded.last().expect("recorded call");
    assert_eq!(input.files, vec![file]);
}

/// 执行项（provider 结果）成功后：以「动作 + 具体 item」记入最近使用，带展示
/// 覆盖与句柄，且即便父动作不可见（默认 `action_visibility=None`）也照样记录。
#[tokio::test]
async fn execution_item_records_item_with_handle_even_if_internal() {
    let runtime = Arc::new(ExecutionRuntime::new());
    let parent = runtime.parent.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let usage = coord.usage_store();

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "fire"))
        .await;
    wait_events(&events, 2).await;
    let entry = {
        let emitted = events.lock().unwrap().clone();
        match &emitted[1] {
            HostToUi::ExecutionResults { items, .. } => items[0].entry.clone(),
            other => panic!("expected ExecutionResults, got {other:?}"),
        }
    };
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "app:firefox".into(),
            invocation_id: InvocationId::new(),
            entry,
        })
        .await;
    wait_events(&events, 3).await;

    let records = usage.recent(10);
    let record = records
        .iter()
        .find(|record| record.action_id == parent && record.item_id == "app:firefox")
        .expect("应记录该 execution 项");
    assert_eq!(record.title_override.as_deref(), Some("Firefox"));
    assert!(record.handle.is_some(), "应带不透明句柄");
}

/// 代次被新查询取代后，旧代次的执行项 Invoke 必须被候选校验拦下（回错误）。
#[tokio::test]
async fn stale_generation_execution_invoke_rejected() {
    let runtime = Arc::new(ExecutionRuntime::new());
    let calls = runtime.calls.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "fire"))
        .await;
    wait_events(&events, 2).await;
    // 新查询推进最新代次；旧代次的候选不再被接受。
    coord
        .handle_ui(text_query(QueryGeneration::INITIAL.next(), "fire"))
        .await;

    let entry = Entry::Invocation(InvocationEntry_for_test(
        ActionId::from_static("flick.builtin.apps.search"),
        "app:firefox",
        ActionInput::none(),
    ));
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "app:firefox".into(),
            invocation_id: InvocationId::new(),
            entry,
        })
        .await;

    // 旧代次已被候选校验挡在协调器入口，运行时不会被调用。
    assert!(
        calls.lock().unwrap().is_empty(),
        "stale generation must not reach runtime invoke"
    );
}

/// 测试辅助：构造一条带 item 身份的 Invocation 条目。
#[allow(non_snake_case)]
fn InvocationEntry_for_test(action_id: ActionId, item_id: &str, input: ActionInput) -> flick_domain::EntryInvocation {
    flick_domain::EntryInvocation {
        action_id,
        item_id: item_id.to_string(),
        input,
        display: None,
    }
}

// ─── 按代次取消在途搜索 ───────────────────────────────────────────────

/// `search_invoke` 会长时间阻塞的伪造 Runtime，用于验证 `handle_ui`
/// 不再被搜索阶段串行阻塞（修复前会阻塞在 `search_invoke` 的 `.await` 上）。
struct SlowSearchRuntime;

#[async_trait]
impl RuntimePort for SlowSearchRuntime {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn route(&self, _query: &str, _input_kind: InputType) -> Vec<RouteItem> {
        vec![make_route_item("id_slow", "Slow", 1.0)]
    }

    async fn search_invoke(
        &self,
        _generation: QueryGeneration,
        _input: ActionInput,
    ) -> Vec<RouteItem> {
        // 模拟最长耗时远超 UI 交互预算的在途搜索。
        tokio::time::sleep(Duration::from_secs(5)).await;
        Vec::new()
    }

    async fn invoke(&self, _request: ActionRequest) -> InvokeOutcome {
        InvokeOutcome::Completed(ActionOutcome::Notice {
            message: "unused".into(),
        })
    }

    async fn cancel(&self, _invocation_id: InvocationId) -> bool {
        false
    }

    async fn surface_closed(&self, _session: SurfaceSessionId) {}
}

/// 关键回归：`handle_ui(QueryChanged)` 不得被 `search_invoke` 阻塞。
///
/// 修复前，阶段二 `search_invoke` 在 `handle_ui` 内串行 `.await`，这里 50ms
/// 超时必然失败（搜索要睡 5s）；修复后阶段二 spawn 到后台，`handle_ui` 立即
/// 返回，从而新代次能立刻进入并取消在途搜索。
#[tokio::test]
async fn newer_generation_cancels_in_flight_search() {
    let gen1 = QueryGeneration::INITIAL;
    let gen2 = gen1.next();
    let runtime = Arc::new(SlowSearchRuntime);
    let (sink, events) = FakeSink::new();
    let coord = Arc::new(ApplicationCoordinator::new(runtime, Arc::new(sink)));

    // 第一次查询：修复后应立即返回，不被 5s 的 search_invoke 阻塞。
    tokio::time::timeout(
        Duration::from_millis(50),
        coord.handle_ui(text_query(gen1, "a")),
    )
    .await
    .expect("handle_ui must not block on search_invoke (gen1)");

    // 新代次立刻进入：同样应立即返回。
    tokio::time::timeout(
        Duration::from_millis(50),
        coord.handle_ui(text_query(gen2, "b")),
    )
    .await
    .expect("handle_ui must not block on search_invoke (gen2)");

    // 给后台任务一点时间，确认过期代次不会补发 ExecutionResults。
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !events.lock().unwrap().iter().any(|event| matches!(
            event,
            HostToUi::ExecutionResults { generation, .. } if *generation == gen1
        )),
        "stale gen1 must not emit ExecutionResults"
    );
}

/// 缺参动作：先回 NeedsInput，再用同一目标补参提交应被放行。
#[tokio::test]
async fn needs_input_action_accepts_refilled_submission() {
    let action_id = ActionId::from_static("test.web.v1.open");
    let mut routes = HashMap::new();
    routes.insert(
        "duck".to_string(),
        (
            vec![RouteItem::action(action_id.clone(), "搜索", 1.0)],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime.clone(), Arc::new(sink));

    coord
        .handle_ui(text_query(QueryGeneration::INITIAL, "duck"))
        .await;
    let result_id = {
        let emitted = events.lock().unwrap();
        match &emitted[0] {
            HostToUi::Routes { items, .. } => items[0].id.clone(),
            other => panic!("expected Routes, got {other:?}"),
        }
    };

    // 第一次调用：动作返回 NeedsInput。
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::Completed(ActionOutcome::NeedsInput {
        field: "query".into(),
        label: "网页搜索".into(),
        placeholder: "输入…".into(),
        prefill: String::new(),
    });
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id,
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(
                action_id.clone(),
                ActionInput::plain_text(""),
            ),
        })
        .await;
    wait_events(&events, 2).await;

    // 第二次调用：目标不在候选快照里，但属于待补参目标，应放行。
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::Completed(ActionOutcome::Notice {
        message: "done".into(),
    });
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "needs-input:query".into(),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(action_id.clone(), ActionInput::plain_text("rust")),
        })
        .await;
    wait_events(&events, 3).await;

    let invocs = invocations.lock().unwrap();
    assert_eq!(invocs.len(), 2, "两次调用都应到达运行时");
    assert_eq!(invocs[1].input.text, "rust");
    let emitted = events.lock().unwrap();
    match emitted.last().unwrap() {
        HostToUi::InvocationCompleted { outcome, .. } => {
            assert!(matches!(outcome, ActionOutcome::Notice { .. }))
        }
        other => panic!("expected InvocationCompleted, got {other:?}"),
    }
}

/// 协调器层：进入 Surface 再关闭后，同一代次下的候选快照仍然有效，
/// 点击另一条结果必须被接受（而不是被 `UnknownAction` 拒绝）。
///
/// 真实 UI 的恢复由 presenter（`restore_surface` / `on_exit_surface`）负责把
/// 代次与候选恢复到进入前的状态；本测试只验证协调器在该代次下仍能匹配快照。
/// 端到端（真实 `PanelState` + 协调器）的复现见
/// `presenter_after_surface_roundtrip_can_invoke_other_result`。
#[tokio::test]
async fn invoke_after_surface_roundtrip_is_accepted() {
    let host_id = ActionId::from_static("flick.builtin.host.info");
    let ip_id = ActionId::from_static("flick.builtin.ip.info");
    let mut routes = HashMap::new();
    routes.insert(
        "host".to_string(),
        (
            vec![
                RouteItem::action(host_id.clone(), "Host", 1.0),
                RouteItem::action(ip_id.clone(), "IP", 0.9),
            ],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    // host 是一个打开 Surface 的动作。
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::SurfaceOpened(SurfaceOpen {
        surface_id: "flick.builtin.host.surface".into(),
        session_id: SurfaceSessionId::new(),
        needs_search: false,
        plugin_id: Some("flick.builtin.host".into()),
        params: BTreeMap::new(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        geometry: None,
        footer: false,
        rendered_by_plugin: false,
    });
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));

    let gen1 = QueryGeneration::INITIAL;
    coord.handle_ui(text_query(gen1, "host")).await;
    wait_events(&events, 1).await;

    // 点击 host：进入 Surface。
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(gen1),
            result_id: format!("action:{host_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(host_id.clone(), ActionInput::plain_text("host")),
        })
        .await;
    wait_events(&events, 2).await;
    assert_eq!(invocations.lock().unwrap().len(), 1, "host 应被调用");

    // 用户关闭 Surface（面板不隐藏，仅退出 surface，发 SurfaceClosed）；
    // presenter 的 on_exit_surface 会 RESTORE 到进入前的代次（不推进）。
    // 因此不重新查询，直接点击另一条 ip 结果——代次仍是 gen1。
    coord
        .handle_ui(UiToHost::Surface(SurfaceEvent::Closed {
            session_id: SurfaceSessionId::new(),
        }))
        .await;

    // 点击另一条结果 ip：必须被接受。
    coord
        .handle_ui(UiToHost::Invoke {
            generation: Some(gen1),
            result_id: format!("action:{ip_id}"),
            invocation_id: InvocationId::new(),
            entry: Entry::action_with_input(ip_id.clone(), ActionInput::plain_text("host")),
        })
        .await;
    wait_events(&events, 3).await;

    let invocs = invocations.lock().unwrap();
    let reached_ip = invocs.iter().any(|r| r.action_id == ip_id);
    let last = events.lock().unwrap().last().cloned();
    assert!(
        reached_ip,
        "surface 返回后点击 ip 必须被接受；实际运行时收到 {invocs:?}，最后一个事件 {last:?}"
    );
}

/// 端到端复现：真实 `PanelState` + 真实协调器。
/// 场景：输入 "host" → 点击打开 Surface 的 host 结果 → 退出 Surface → 点击 ip 结果。
/// 期望：ip 必须被调起（进入 `invocations`）。
#[tokio::test]
async fn presenter_after_surface_roundtrip_can_invoke_other_result() {
    use flick_application::{PanelAction, PanelEvent, PanelState};

    let host_id = ActionId::from_static("flick.builtin.host.info");
    let ip_id = ActionId::from_static("flick.builtin.ip.info");
    let mut routes = HashMap::new();
    routes.insert(
        "host".to_string(),
        (
            vec![
                RouteItem::action(host_id.clone(), "Host", 1.0),
                RouteItem::action(ip_id.clone(), "IP", 0.9),
            ],
            Duration::ZERO,
        ),
    );
    let runtime = Arc::new(FakeRuntime::with_routes(routes));
    let invocations = runtime.invocations.clone();
    *runtime.invoke_outcome.lock().unwrap() = InvokeOutcome::SurfaceOpened(SurfaceOpen {
        surface_id: "flick.builtin.host.surface".into(),
        session_id: SurfaceSessionId::new(),
        needs_search: false,
        plugin_id: Some("flick.builtin.host".into()),
        params: BTreeMap::new(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        geometry: None,
        footer: false,
        rendered_by_plugin: false,
    });
    let (sink, events) = FakeSink::new();
    let coord = ApplicationCoordinator::new(runtime, Arc::new(sink));
    let mut panel = PanelState::new();
    let now = Instant::now();

    // 面板可见。
    let _ = panel.update_at(PanelEvent::Show { activation_token: None }, now);

    // 用户输入 "host" → 防抖刷新 → 发出 QueryChanged。
    let _ = panel.update_at(PanelEvent::InputChanged("host".into()), now);
    let acts = panel.update_at(
        PanelEvent::DebounceFlush { revision: panel.debounce_revision() },
        now,
    );
    for a in &acts {
        if let PanelAction::SendToHost(msg) = a {
            coord.handle_ui(msg.clone()).await;
        }
    }
    wait_events(&events, 1).await;

    // 把协调器发出的 Routes 回灌 presenter。
    let routes_evt = {
        let ev = events.lock().unwrap();
        ev.iter()
            .find(|e| matches!(e, HostToUi::Routes { .. }))
            .cloned()
            .expect("应有 Routes")
    };
    if let HostToUi::Routes { generation, items } = routes_evt {
        let _ = panel.update_at(PanelEvent::Routes { generation, items }, now);
    }
    assert_eq!(panel.routes.len(), 2, "presenter 应有两条候选");

    // 选中第一条（host）并触发 → Invoke。
    panel.selection.index = 0;
    let acts = panel.update_at(PanelEvent::Submitted, now);
    for a in &acts {
        if let PanelAction::SendToHost(msg) = a {
            coord.handle_ui(msg.clone()).await;
        }
    }
    wait_events(&events, 2).await;
    assert_eq!(invocations.lock().unwrap().len(), 1, "host 应被调起");

    // 协调器发出 SurfaceOpened{None} → 外壳调用 restore_surface。
    if let Some(HostToUi::SurfaceOpened { open, .. }) = events
        .lock()
        .unwrap()
        .iter()
        .find(|e| matches!(e, HostToUi::SurfaceOpened { .. }))
        .cloned()
    {
        let needs_search = open.needs_search;
        panel.restore_surface(open, String::new(), needs_search, now);
    }

    // 用户点击左上角图标 → CloseSurface（栈空 → SurfaceBack → on_exit_surface）。
    let acts = panel.update_at(PanelEvent::SurfaceBack, now);
    for a in &acts {
        if let PanelAction::SendToHost(msg) = a {
            coord.handle_ui(msg.clone()).await;
        }
    }

    // 退出后应回到含两条候选的结果列表。
    assert_eq!(
        panel.routes.len(),
        2,
        "退出 Surface 后应恢复原来的两条候选"
    );

    // 选中第二条（ip）并触发。
    panel.selection.index = 1;
    let acts = panel.update_at(PanelEvent::Submitted, now);
    let mut ip_msg = None;
    for a in &acts {
        if let PanelAction::SendToHost(msg) = a {
            ip_msg = Some(msg.clone());
            coord.handle_ui(msg.clone()).await;
        }
    }
    wait_events(&events, 3).await;

    let invocs = invocations.lock().unwrap();
    assert!(
        invocs.iter().any(|r| r.action_id == ip_id),
        "退出 Surface 后点击 ip 必须被接受；实际收到 {invocs:?}；发出的消息 {ip_msg:?}"
    );
}
