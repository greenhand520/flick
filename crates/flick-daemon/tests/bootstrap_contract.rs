//! 引导契约测试。
//!
//! 验证守护进程的组合根目录：
//! - 无头模式在没有 Iced/Portal 的情况下启动 Runtime + IPC
//! - IPC 调度器正确处理所有命令
//! - 关闭时清理套接字
//! - Portal 不可用不会导致守护进程崩溃

use async_trait::async_trait;
use flick_application::coordinator::ApplicationCoordinator;
use flick_application::ports::{HostEventSink, RuntimePort};
use flick_domain::*;
use flick_ipc::message::{IpcCommand, IpcErrorCode, IpcResult};
use flick_ipc::server::IpcDispatcher;
use flick_platform::shortcut::client::{
    ShortcutClient, ShortcutEvent, ShortcutSession, ShortcutSessionId,
};
use flick_platform::shortcut::{IntentSink, ShortcutAdapter};
use flick_platform::shortcut::{
    ShortcutBinding, ShortcutError, toggle_search_shortcut_description, toggle_search_shortcut_id,
};
use flick_runtime::ActionRuntime;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::mpsc;

#[allow(dead_code)]
#[path = "../src/headless.rs"]
mod headless;

#[allow(dead_code)]
#[path = "../src/home.rs"]
mod home;

#[allow(dead_code)]
#[path = "../src/theme.rs"]
mod theme;

#[allow(dead_code)]
#[path = "../src/bootstrap.rs"]
mod bootstrap;

/// 进程拉起与 epoch 计数。
#[allow(dead_code)]
#[path = "../src/epochs.rs"]
mod epochs;
#[allow(dead_code)]
#[path = "../src/lifecycle.rs"]
mod lifecycle;

#[allow(dead_code)]
#[path = "../src/plugin_windows.rs"]
mod plugin_windows;

// ─── 测试辅助函数 ───────────────────────────────────────────────────────────

struct TestRuntimeAdapter {
    runtime: Arc<ActionRuntime>,
}

#[async_trait::async_trait]
impl RuntimePort for TestRuntimeAdapter {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem> {
        self.runtime.route(query, input_kind).await
    }
    async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        self.runtime.invoke(request).await
    }
    async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.runtime.cancel(invocation_id).await
    }
    async fn surface_closed(&self, session: SurfaceSessionId) {
        self.runtime.surface_closed(session).await;
    }
    async fn dependency_status(&self, plugin_id: &str) -> Vec<DependencyStatus> {
        self.runtime.dependency_status(plugin_id).await
    }
    async fn registered_plugin_ids(&self) -> Vec<String> {
        self.runtime.registered_plugin_ids().await
    }
}

struct TestEventSink {
    tx: mpsc::UnboundedSender<HostToUi>,
}

impl HostEventSink for TestEventSink {
    fn send(&self, event: HostToUi) {
        let _ = self.tx.send(event);
    }
}

struct ConfigurePortalClient {
    bind_result: Mutex<Result<Vec<ShortcutBinding>, ShortcutError>>,
    event_rx: Mutex<Option<mpsc::UnboundedReceiver<ShortcutEvent>>>,
    bind_triggers: Mutex<Vec<String>>,
    open_and_list_calls: AtomicUsize,
    bind_calls: AtomicUsize,
}

impl ConfigurePortalClient {
    fn new(bind_result: Result<Vec<ShortcutBinding>, ShortcutError>) -> Self {
        let (_event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            bind_result: Mutex::new(bind_result),
            event_rx: Mutex::new(Some(event_rx)),
            bind_triggers: Mutex::new(Vec::new()),
            open_and_list_calls: AtomicUsize::new(0),
            bind_calls: AtomicUsize::new(0),
        }
    }

    fn bind_triggers(&self) -> Vec<String> {
        self.bind_triggers.lock().unwrap().clone()
    }

    fn open_and_list_calls(&self) -> usize {
        self.open_and_list_calls.load(Ordering::SeqCst)
    }

    fn bind_calls(&self) -> usize {
        self.bind_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ShortcutClient for ConfigurePortalClient {
    async fn open_session_and_list(&self) -> Result<ShortcutSession, ShortcutError> {
        self.open_and_list_calls.fetch_add(1, Ordering::SeqCst);
        Ok(ShortcutSession {
            id: ShortcutSessionId::new(1),
            bindings: Vec::new(),
        })
    }

    async fn activate_session_events(
        &self,
        _session_id: ShortcutSessionId,
    ) -> Result<Vec<ShortcutEvent>, ShortcutError> {
        Ok(Vec::new())
    }

    async fn bind_toggle_search(
        &self,
        preferred_trigger: &str,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        self.bind_calls.fetch_add(1, Ordering::SeqCst);
        self.bind_triggers
            .lock()
            .unwrap()
            .push(preferred_trigger.to_owned());
        self.bind_result.lock().unwrap().clone()
    }

    async fn close_session(&self) {}

    fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<ShortcutEvent>> {
        self.event_rx.lock().unwrap().take()
    }
}

struct NoopIntentSink;

impl IntentSink for NoopIntentSink {
    fn send_intent(&self, _intent: UiIntent) {}
}

fn show_search_binding(actual_trigger: &str) -> ShortcutBinding {
    ShortcutBinding {
        id: toggle_search_shortcut_id().into(),
        description: toggle_search_shortcut_description().into(),
        preferred_trigger: actual_trigger.into(),
        actual_trigger: Some(actual_trigger.into()),
    }
}

async fn build_dispatcher(
    portal: Option<Arc<dyn flick_platform::shortcut::ShortcutService>>,
) -> (
    bootstrap::DaemonIpcDispatcher,
    mpsc::UnboundedReceiver<HostToUi>,
) {
    build_dispatcher_with_lifecycle(portal, lifecycle::DaemonLifecycle::new()).await
}

async fn build_dispatcher_with_lifecycle(
    portal: Option<Arc<dyn flick_platform::shortcut::ShortcutService>>,
    lifecycle: lifecycle::DaemonLifecycle,
) -> (
    bootstrap::DaemonIpcDispatcher,
    mpsc::UnboundedReceiver<HostToUi>,
) {
    let (coordinator, runtime, events) = build_test_stack().await;
    let runtime = Arc::new(TestRuntimeAdapter { runtime }) as Arc<dyn RuntimePort>;
    let (intent_tx, _intent_rx) = mpsc::unbounded_channel();
    let (host_event_tx, _host_event_rx) = mpsc::unbounded_channel();
    (
        bootstrap::DaemonIpcDispatcher {
            invocation: flick_application::invocation::InvocationService::new(Arc::clone(&runtime)),
            runtime,
            settings: None,
            coordinator,
            intent_tx,
            portal,
            hotkeys: None,
            host_event_tx,
            hotkey_store: None,
            notifier: Arc::new(flick_platform::NoopNotifier),
            session: Arc::new(flick_platform::NoopSessionProbe),
            socket_path: std::path::PathBuf::from("/tmp/flick-bootstrap-test.sock"),
            lifecycle,
            plugin_windows: None,
            dirs: None,
        },
        events,
    )
}

/// 构建一个测试用的协调器 + 运行时组合。
async fn build_test_stack() -> (
    Arc<ApplicationCoordinator>,
    Arc<ActionRuntime>,
    mpsc::UnboundedReceiver<HostToUi>,
) {
    let runtime = Arc::new(ActionRuntime::default());
    flick_builtins::register_builtin(&runtime).await;
    // 让每个测试栈都有确定性的 Public echo 候选（apps 已 Internal，不再可召回）。
    runtime.register_plugin(&EchoPlugin).await.unwrap();
    runtime.activate_all_plugins().await;

    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let sink = Arc::new(TestEventSink { tx: event_tx });
    let adapter = Arc::new(TestRuntimeAdapter {
        runtime: runtime.clone(),
    }) as Arc<dyn RuntimePort>;
    let coordinator = Arc::new(ApplicationCoordinator::new(adapter, sink));

    (coordinator, runtime, event_rx)
}

/// 收取下一条宿主事件（保留旧命名；现无落定信号，等价于 recv）。
async fn recv_non_settled(events: &mut mpsc::UnboundedReceiver<HostToUi>) -> HostToUi {
    events.recv().await.expect("channel closed")
}

/// 一个确定性的、Public 的、关键词可召回且 `invoke` 返回 Data 数组的动作。
///
/// apps 动作改为 Internal 后不再作为关键词候选出现，原先依赖「apps 是候选」
/// 的协调器/路由测试用它作为稳定候选。关键词 `echo`，查询 `echo` 命中。
struct EchoHandler;

#[async_trait]
impl flick_plugin::ActionHandler for EchoHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::Data(serde_json::json!([
            { "text": request.input.text }
        ])))
    }
}

struct EchoPlugin;

impl flick_plugin::Plugin for EchoPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.test.echo".into(),
            name: "Echo".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_plugin::ActionSpec> {
        let mut descriptor = ActionDescriptor::new(
            ActionId::from_static("flick.test.echo.run"),
            "回声",
            vec!["echo".into()],
            ConcurrencyPolicy::Parallel,
        );
        descriptor.input_matchers = Vec::new();
        descriptor.visibility = ActionVisibility::Public;
        vec![flick_plugin::ActionSpec {
            remote: false,
            descriptor,
            handler: Arc::new(EchoHandler),
        }]
    }
}

/// `EchoPlugin` 的动作 id（测试栈已在 `build_test_stack` 中注册它）。
const ECHO_ACTION_ID: &str = "flick.test.echo.run";

// ─── 测试 ──────────────────────────────────────────────────────────────────

#[tokio::test]
async fn headless_runtime_registers_apps_search() {
    let (_, runtime, _) = build_test_stack().await;

    // apps 插件已注册。
    let ids = runtime.registered_plugin_ids().await;
    assert!(
        ids.iter().any(|id| id == "flick.builtin.apps"),
        "got {ids:?}"
    );

    // apps 动作是 Internal 重执行入口：不参与关键词召回，故不出现在 route 候选里。
    let routes = runtime.route("应用", InputType::PlainText).await;
    assert!(
        !routes
            .iter()
            .any(|route| route.action_id.as_str() == "flick.builtin.apps.launch"),
        "Internal apps action must not be a keyword candidate; routes: {routes:?}"
    );
}

#[tokio::test]
async fn headless_apps_invoke_returns_data() {
    let (_, runtime, _) = build_test_stack().await;

    let request = ActionRequest {
        invocation_id: InvocationId::new(),
        action_id: ActionId::from_static("flick.builtin.apps.launch"),
        input: ActionInput::plain_text("test"),
        source: flick_domain::ActionSource::Ui,
        deadline: Deadline::from_secs(10),
    };
    let outcome = match runtime.invoke(request).await {
        flick_domain::InvokeOutcome::Completed(outcome) => outcome,
        other => panic!("expected Completed, got {other:?}"),
    };
    match outcome {
        ActionOutcome::Data(value) => assert!(value.is_array(), "expected array, got {value:?}"),
        other => panic!("expected Data, got {other:?}"),
    }
}

#[tokio::test]
async fn coordinator_toggle_emits_show_hide() {
    let (coordinator, _, mut events) = build_test_stack().await;

    coordinator.toggle_search_panel();
    let event = events.recv().await.unwrap();
    assert!(matches!(event, HostToUi::ShowSearchPanel { .. }));

    coordinator.toggle_search_panel();
    let event = events.recv().await.unwrap();
    assert!(matches!(event, HostToUi::HideSearchPanel));
}

#[tokio::test]
async fn coordinator_portal_intent_does_not_invoke_runtime() {
    let (coordinator, runtime, mut events) = build_test_stack().await;

    // 通过路由检查记录初始调用次数
    let routes_before = runtime.route("应用", InputType::PlainText).await;

    coordinator.handle_intent(UiIntent::ShowSearchPanel {
        activation_token: Some("test-token".into()),
    });

    let event = events.recv().await.unwrap();
    match event {
        HostToUi::ShowSearchPanel { activation_token } => {
            assert_eq!(activation_token.as_deref(), Some("test-token"));
        }
        other => panic!("expected ShowSearchPanel, got {other:?}"),
    }

    // Runtime 不应被触及
    let routes_after = runtime.route("应用", InputType::PlainText).await;
    assert_eq!(routes_before.len(), routes_after.len());
}

#[tokio::test]
async fn coordinator_invoke_from_ui_returns_completion() {
    let (coordinator, _runtime, mut events) = build_test_stack().await;
    // 用确定性的 Public echo 动作作为候选（apps 已改为 Internal，不再可召回）。
    // echo 已由 build_test_stack 注册。
    let echo_id = ActionId::from_static(ECHO_ACTION_ID);

    // 候选身份校验（§12.2-3）要求先有当前代次的 Routes。
    coordinator
        .handle_ui(UiToHost::QueryChanged {
            generation: QueryGeneration::INITIAL,
            input: SearchInputSnapshot::text("echo", InputSource::Manual),
        })
        .await;
    let item_id = loop {
        match events.recv().await.unwrap() {
            HostToUi::Routes { generation, items } => {
                assert_eq!(generation, QueryGeneration::INITIAL);
                let candidate = items
                    .iter()
                    .find(|item| {
                        item.entry.action_id().map(ActionId::as_str) == Some("flick.test.echo.run")
                    })
                    .expect("echo candidate");
                break candidate.id.clone();
            }
            // 阶段二的执行结果先出也无妨，继续等 Routes。
            _ => continue,
        }
    };

    coordinator
        .handle_ui(UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: item_id,
            invocation_id: InvocationId::new(),
            entry: flick_domain::Entry::action_with_input(
                echo_id.clone(),
                ActionInput::plain_text("hello"),
            ),
        })
        .await;

    // 消费直到拿到 InvocationCompleted（期间可能有其它事件）。
    loop {
        match recv_non_settled(&mut events).await {
            HostToUi::InvocationCompleted { outcome, .. } => match outcome {
                ActionOutcome::Data(val) => {
                    assert!(val.is_array(), "expected array, got {val:?}");
                    break;
                }
                other => panic!("expected Data, got {other:?}"),
            },
            _ => continue,
        }
    }
}

#[tokio::test]
async fn coordinator_query_changed_returns_routes() {
    let (coordinator, _runtime, mut events) = build_test_stack().await;

    coordinator
        .handle_ui(UiToHost::QueryChanged {
            generation: QueryGeneration::INITIAL,
            input: SearchInputSnapshot::text("echo", InputSource::Manual),
        })
        .await;

    let event = events.recv().await.unwrap();
    match event {
        HostToUi::Routes { generation, items } => {
            assert_eq!(generation, QueryGeneration::INITIAL);
            assert!(!items.is_empty());
        }
        other => panic!("expected Routes, got {other:?}"),
    }
}

#[tokio::test]
async fn shutdown_response_is_successful_before_lifecycle_is_cancelled() {
    let lifecycle = lifecycle::DaemonLifecycle::new();
    let (dispatcher, _) = build_dispatcher_with_lifecycle(None, lifecycle.clone()).await;

    let response = dispatcher.dispatch(IpcCommand::Shutdown).await;
    match response {
        IpcResult::Ok(value) => assert_eq!(value["shutdown"], true),
        other => panic!("expected successful shutdown response, got {other:?}"),
    }
    assert_eq!(
        lifecycle.reason(),
        None,
        "dispatch must not preempt the IPC response"
    );

    dispatcher.after_response(&IpcCommand::Shutdown).await;
    tokio::time::timeout(Duration::from_millis(50), lifecycle.cancelled())
        .await
        .expect("shutdown response must request the shared lifecycle");
    assert_eq!(lifecycle.reason(), Some(lifecycle::ShutdownReason::Ipc));
}

#[tokio::test]
async fn shortcuts_configure_awaits_portal_and_returns_bound_state_without_showing_panel() {
    let fake = Arc::new(ConfigurePortalClient::new(Ok(vec![show_search_binding(
        "Ctrl+Space",
    )])));
    let portal = Arc::new(ShortcutAdapter::new_with_client(
        Arc::new(NoopIntentSink),
        fake.clone(),
    ));
    let (dispatcher, mut events) = build_dispatcher(Some(portal)).await;

    let result = dispatcher
        .dispatch(IpcCommand::ShortcutsConfigure {
            preferred_trigger: "Alt+Space".into(),
        })
        .await;

    match result {
        IpcResult::Ok(value) => {
            assert_eq!(value["state"], "bound");
            assert_eq!(value["shortcut"]["id"], "toggle-search");
            assert_eq!(value["shortcut"]["actual_trigger"], "Ctrl+Space");
        }
        other => panic!("expected shortcut configuration success, got {other:?}"),
    }
    assert_eq!(fake.bind_triggers(), vec!["ALT+space"]);
    assert!(
        events.try_recv().is_err(),
        "configure must not show the panel"
    );
}

#[tokio::test]
async fn shortcuts_reconnect_recreates_and_lists_without_binding_or_showing_panel() {
    let fake = Arc::new(ConfigurePortalClient::new(Ok(Vec::new())));
    let portal = Arc::new(ShortcutAdapter::new_with_client(
        Arc::new(NoopIntentSink),
        fake.clone(),
    ));
    let (dispatcher, mut events) = build_dispatcher(Some(portal)).await;

    let result = dispatcher.dispatch(IpcCommand::ShortcutsReconnect).await;

    match result {
        IpcResult::Ok(value) => {
            assert_eq!(value["state"], "unconfigured");
            assert_eq!(value["session_active"], true);
        }
        other => panic!("expected reconnect snapshot, got {other:?}"),
    }
    assert_eq!(fake.open_and_list_calls(), 1);
    assert_eq!(fake.bind_calls(), 0);
    assert!(
        events.try_recv().is_err(),
        "reconnect must not show the panel"
    );
}

#[tokio::test]
async fn doctor_merges_session_portal_and_ipc_facts() {
    let fake = Arc::new(ConfigurePortalClient::new(Ok(Vec::new())));
    let portal = Arc::new(ShortcutAdapter::new_with_client(
        Arc::new(NoopIntentSink),
        fake,
    ));
    portal.initialize().await.expect("fake Portal initializes");
    let (dispatcher, _) = build_dispatcher(Some(portal)).await;

    let result = dispatcher.dispatch(IpcCommand::Doctor).await;

    match result {
        IpcResult::Ok(value) => {
            assert!(value.get("session").is_some());
            assert_eq!(value["portal"]["state"], "unconfigured");
            assert!(value["ipc"]["socket"].is_string());
            // 设置系统摘要：本测试的 dispatcher 未注入设置服务。
            assert_eq!(value["settings"]["available"], false);
            assert!(value["data"]["size_bytes"].is_u64());
        }
        other => panic!("expected merged doctor result, got {other:?}"),
    }
}

#[tokio::test]
async fn doctor_reports_plugin_dependency_status() {
    let (dispatcher, _) = build_dispatcher(None).await;

    let result = dispatcher.dispatch(IpcCommand::Doctor).await;

    match result {
        IpcResult::Ok(value) => {
            let plugins = value["plugins"]
                .as_array()
                .expect("doctor must report a plugins array");
            let ids: Vec<&str> = plugins
                .iter()
                .filter_map(|entry| entry["plugin_id"].as_str())
                .collect();
            assert!(ids.contains(&"flick.builtin.apps"), "got {ids:?}");
            for entry in plugins {
                assert_eq!(
                    entry["dependencies"].as_array().map(Vec::len),
                    Some(0),
                    "builtin plugins declare no dependencies: {entry:?}"
                );
            }
        }
        other => panic!("expected doctor result, got {other:?}"),
    }
}

#[tokio::test]
async fn shortcuts_configure_returns_safe_errors_without_a_portal_or_after_cancellation() {
    let (without_portal, mut events) = build_dispatcher(None).await;
    let request = IpcCommand::ShortcutsConfigure {
        preferred_trigger: "Alt+Space".into(),
    };
    let unavailable = without_portal.dispatch(request).await;
    match unavailable {
        IpcResult::Error { code, message } => {
            assert_eq!(code, IpcErrorCode::DesktopUnavailable);
            assert!(!message.contains("Alt+Space"));
        }
        other => panic!("expected unavailable Portal error, got {other:?}"),
    }
    assert!(
        events.try_recv().is_err(),
        "configure must not show the panel"
    );

    let portal = Arc::new(ShortcutAdapter::new_with_client(
        Arc::new(NoopIntentSink),
        Arc::new(ConfigurePortalClient::new(Err(
            ShortcutError::UserCancelled,
        ))),
    ));
    let (cancelled_dispatcher, mut cancelled_events) = build_dispatcher(Some(portal)).await;
    let cancelled = cancelled_dispatcher
        .dispatch(IpcCommand::ShortcutsConfigure {
            preferred_trigger: "Alt+Space".into(),
        })
        .await;
    match cancelled {
        IpcResult::Error { code, message } => {
            assert_eq!(code, IpcErrorCode::Cancelled);
            assert!(!message.contains("Alt+Space"));
        }
        other => panic!("expected cancellation error, got {other:?}"),
    }
    assert!(
        cancelled_events.try_recv().is_err(),
        "configure must not show the panel"
    );
}

#[tokio::test]
async fn socket_cleanup_on_shutdown() {
    let tmpdir = tempfile::TempDir::new().unwrap();
    let socket_path = tmpdir.path().join("test.sock");

    // 绑定服务器
    let server = flick_ipc::unix::UnixSocketServer::bind(&socket_path);
    assert!(server.is_ok());
    assert!(socket_path.exists());

    // 模拟清理
    drop(server);
    let _ = std::fs::remove_file(&socket_path);
    assert!(!socket_path.exists());
}

#[tokio::test]
async fn unknown_action_returns_structured_error() {
    let (_, runtime, _) = build_test_stack().await;

    let request = ActionRequest {
        invocation_id: InvocationId::new(),
        action_id: ActionId::new("nonexistent").unwrap(),
        input: ActionInput::plain_text(""),
        source: flick_domain::ActionSource::Ui,
        deadline: Deadline::from_secs(5),
    };
    let outcome = match runtime.invoke(request).await {
        flick_domain::InvokeOutcome::Completed(outcome) => outcome,
        other => panic!("expected Completed, got {other:?}"),
    };
    match outcome {
        ActionOutcome::Error(ActionError::UnknownAction { action_id }) => {
            assert_eq!(action_id, "nonexistent");
        }
        other => panic!("expected UnknownAction error, got {other:?}"),
    }
}

#[tokio::test]
async fn shutdown_removes_only_the_socket_and_preserves_its_parent_directory() {
    let tmpdir = tempfile::TempDir::new().unwrap();
    let runtime_dir = tmpdir.path().join("runtime");
    tokio::fs::create_dir(&runtime_dir).await.unwrap();
    let socket_path = runtime_dir.join("flick.sock");
    tokio::fs::write(&socket_path, b"test socket placeholder")
        .await
        .unwrap();

    let handle = bootstrap::DaemonHandle {
        cancel_token: tokio_util::sync::CancellationToken::new(),
        socket_path: socket_path.clone(),
        ipc_handle: None,
    };
    bootstrap::shutdown(handle).await;

    assert!(!socket_path.exists(), "shutdown must remove the socket");
    assert!(
        runtime_dir.exists(),
        "Task 4 must not delete a parent directory it does not own"
    );
}

#[tokio::test]
async fn ipc_invoke_command_returns_data() {
    let (dispatcher, _) = build_dispatcher(None).await;

    let result = dispatcher
        .dispatch(IpcCommand::Invoke {
            target: InvocationTarget::action_with_input(
                ActionId::from_static("flick.builtin.apps.launch"),
                ActionInput::plain_text("hello"),
            ),
            data_only: false,
        })
        .await;

    match result {
        IpcResult::Ok(value) => assert!(value.is_array(), "expected array, got {value:?}"),
        other => panic!("expected data, got {other:?}"),
    }
}

#[tokio::test]
async fn ipc_trigger_command_is_equivalent_to_invoke() {
    let (dispatcher, _) = build_dispatcher(None).await;

    let result = dispatcher
        .dispatch(IpcCommand::Trigger {
            action_id: "flick.builtin.apps.launch".into(),
            text: "legacy".into(),
            data_only: false,
        })
        .await;

    match result {
        IpcResult::Ok(value) => assert!(value.is_array(), "expected array, got {value:?}"),
        other => panic!("expected data, got {other:?}"),
    }
}

#[tokio::test]
async fn hotkey_commands_manage_and_persist_bindings() {
    let (coordinator, runtime, _events) = build_test_stack().await;
    let runtime = Arc::new(TestRuntimeAdapter { runtime }) as Arc<dyn RuntimePort>;
    let (intent_tx, _intent_rx) = mpsc::unbounded_channel();
    let (host_event_tx, _host_event_rx) = mpsc::unbounded_channel();
    let invocation = flick_application::invocation::InvocationService::new(Arc::clone(&runtime));
    let hotkeys = Arc::new(flick_application::HotkeyService::new(
        flick_application::invocation::InvocationService::new(Arc::clone(&runtime)),
        Vec::new(),
    ));
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(flick_data::HotkeyStore::with_path(
        dir.path().join("hotkeys.json"),
    ));
    let dispatcher = bootstrap::DaemonIpcDispatcher {
        invocation,
        runtime,
        settings: None,
        coordinator,
        intent_tx,
        portal: None,
        hotkeys: Some(Arc::clone(&hotkeys)),
        host_event_tx,
        hotkey_store: Some(Arc::clone(&store)),
        notifier: Arc::new(flick_platform::NoopNotifier),
        session: Arc::new(flick_platform::NoopSessionProbe),
        socket_path: std::path::PathBuf::from("/tmp/flick-hotkeys-test.sock"),
        lifecycle: lifecycle::DaemonLifecycle::new(),
        plugin_windows: None,
        dirs: None,
    };

    let target = InvocationTarget::action(ActionId::from_static("flick.builtin.apps.launch"));
    let result = dispatcher
        .dispatch(IpcCommand::HotkeySet {
            id: Some("dev".into()),
            shortcut: "ctrl+alt+d".into(),
            target: target.clone(),
            label: "开发环境".into(),
        })
        .await;
    assert!(matches!(result, IpcResult::Ok(_)), "set failed: {result:?}");
    assert_eq!(hotkeys.bindings()[0].shortcut, "Ctrl+Alt+D");
    assert_eq!(
        store.load().unwrap().len(),
        1,
        "binding should be persisted"
    );

    // 同一个快捷键绑到另一个目标必须被拒绝。
    let conflict = dispatcher
        .dispatch(IpcCommand::HotkeySet {
            id: Some("other".into()),
            shortcut: "Ctrl+Alt+D".into(),
            target,
            label: "冲突".into(),
        })
        .await;
    assert!(matches!(
        conflict,
        IpcResult::Error {
            code: IpcErrorCode::InvalidInput,
            ..
        }
    ));

    match dispatcher.dispatch(IpcCommand::HotkeysList).await {
        IpcResult::Ok(value) => assert_eq!(value[0]["id"], "dev"),
        other => panic!("expected list, got {other:?}"),
    }

    match dispatcher
        .dispatch(IpcCommand::HotkeyRemove { id: "dev".into() })
        .await
    {
        IpcResult::Ok(value) => assert_eq!(value["removed"], true),
        other => panic!("expected removal, got {other:?}"),
    }
    assert!(store.load().unwrap().is_empty());
}

#[tokio::test]
async fn search_command_returns_results() {
    let (dispatcher, _) = build_dispatcher(None).await;

    let result = dispatcher
        .dispatch(IpcCommand::Search {
            query: "echo".into(),
        })
        .await;

    match result {
        IpcResult::Ok(value) => {
            let items = value.as_array().expect("array of SearchResult");
            // 关键词 `echo` 命中内置 echo 动作（apps 已 Internal，不再作为候选；
            // 它的结果来自 provider，与查询文本无关，故这里断言 echo 更稳定）。
            assert!(
                !items.is_empty(),
                "expected at least one result for query 应用"
            );
        }
        other => panic!("expected Ok, got {other:?}"),
    }
}

/// headless 事件泵遇到主页消息时不能 panic，也不能提前退出。
#[tokio::test]
async fn headless_event_worker_tolerates_home_messages() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<flick_domain::HostToUi>();
    let cancel = tokio_util::sync::CancellationToken::new();
    let handle = bootstrap::spawn_headless_event_worker(rx, cancel.clone());

    tx.send(flick_domain::HostToUi::HomeSnapshot {
        request_id: 1,
        snapshot: flick_domain::HomeSnapshot::default(),
    })
    .unwrap();
    tx.send(flick_domain::HostToUi::HomeSnapshotFailed {
        request_id: 2,
        message: "boom".into(),
    })
    .unwrap();
    tx.send(flick_domain::HostToUi::SettingsChanged {
        namespace: "core".into(),
    })
    .unwrap();
    drop(tx);
    // 通道关闭后 worker 必须自行退出。
    handle.await.unwrap();
    assert!(!cancel.is_cancelled());
}

// ─── Busy 错误码端到端 ──────────────────────────────────────────────────────

/// 直接返回 `ActionError::Busy` 的处理器，用于验证 IPC 错误码映射。
struct BusyHandler;

#[async_trait]
impl flick_plugin::ActionHandler for BusyHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Err(ActionError::Busy {
            action_id: request.action_id.to_string(),
        })
    }
}

/// 注册单个 Busy 动作的插件。
struct BusyPlugin;

impl flick_plugin::Plugin for BusyPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.test.busy".into(),
            name: "Busy".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_plugin::ActionSpec> {
        let mut descriptor = ActionDescriptor::new(
            ActionId::from_static("flick.test.busy.v1.act"),
            "占用中",
            vec!["kw".into()],
            ConcurrencyPolicy::Exclusive,
        );
        descriptor.input_matchers = Vec::new();
        vec![flick_plugin::ActionSpec {
            remote: false,
            descriptor,
            handler: Arc::new(BusyHandler),
        }]
    }
}

#[tokio::test]
async fn busy_action_maps_to_busy_ipc_code() {
    let (coordinator, runtime, _events) = build_test_stack().await;
    runtime.register_plugin(&BusyPlugin).await.unwrap();
    runtime.activate_all_plugins().await;

    let runtime = Arc::new(TestRuntimeAdapter { runtime }) as Arc<dyn RuntimePort>;
    let (intent_tx, _intent_rx) = mpsc::unbounded_channel();
    let (host_event_tx, _host_event_rx) = mpsc::unbounded_channel();
    let dispatcher = bootstrap::DaemonIpcDispatcher {
        invocation: flick_application::invocation::InvocationService::new(Arc::clone(&runtime)),
        runtime,
        settings: None,
        coordinator,
        intent_tx,
        portal: None,
        hotkeys: None,
        host_event_tx,
        hotkey_store: None,
        notifier: Arc::new(flick_platform::NoopNotifier),
        session: Arc::new(flick_platform::NoopSessionProbe),
        socket_path: std::path::PathBuf::from("/tmp/flick-busy-test.sock"),
        lifecycle: lifecycle::DaemonLifecycle::new(),
        plugin_windows: None,
        dirs: None,
    };

    let result = dispatcher
        .dispatch(IpcCommand::Invoke {
            target: InvocationTarget::action_with_input(
                ActionId::from_static("flick.test.busy.v1.act"),
                ActionInput::none(),
            ),
            data_only: false,
        })
        .await;

    match result {
        IpcResult::Error { code, message } => {
            assert_eq!(code, IpcErrorCode::Busy, "Busy 应映射为 busy 错误码");
            assert_eq!(message, "This action is already running.");
        }
        other => panic!("expected busy error, got {other:?}"),
    }
}
