//! 集成测试：`register_builtin` 必须注册应用搜索插件。

use flick_builtins::register_builtin;
use flick_runtime::ActionRuntime;

#[tokio::test]
async fn register_builtin_registers_apps_plugin() {
    let runtime = ActionRuntime::default();
    register_builtin(&runtime).await;
    let route = runtime
        .route("app", flick_domain::InputType::PlainText)
        .await;
    assert!(
        route
            .iter()
            .any(|item| item.action_id.as_str() == "flick.builtin.apps.search")
    );
}

/// 先占用 Apps 的动作 id，让第一个内置插件注册失败；后续插件必须继续注册。
#[tokio::test]
async fn register_builtin_continues_after_one_failure() {
    struct BlockingHandler;

    #[async_trait::async_trait]
    impl flick_runtime::ActionHandler for BlockingHandler {
        async fn invoke(
            &self,
            _request: flick_domain::ActionRequest,
            _context: flick_domain::PluginContext,
        ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
            Ok(flick_domain::ActionOutcome::Data(serde_json::json!({})))
        }
    }

    let runtime = ActionRuntime::default();
    runtime
        .register_action(
            "test.blocker",
            flick_domain::ActionDescriptor::new(
                flick_domain::ActionId::from_static("flick.builtin.apps.search"),
                "blocker",
                vec!["kw".into()],
                flick_domain::ConcurrencyPolicy::Parallel,
            ),
            std::sync::Arc::new(BlockingHandler),
        )
        .await;

    register_builtin(&runtime).await;

    assert!(!runtime.registration_failures().is_empty());
    assert!(
        runtime
            .registered_plugin_ids()
            .await
            .iter()
            .any(|id| id == "flick.builtin.ocr")
    );
}

/// 应用搜索结果必须作为独立 Provider 暴露，UI 才能渲染「应用」小节。
#[tokio::test]
async fn apps_are_exposed_as_search_provider_with_application_section() {
    use flick_builtins::apps::AppsPlugin;
    use flick_domain::{InputContext, InputSource, QueryGeneration, SearchInputSnapshot};

    let dir = tempfile::tempdir().unwrap();
    let apps_dir = dir.path().join("applications");
    std::fs::create_dir_all(&apps_dir).unwrap();
    std::fs::write(
        apps_dir.join("true.desktop"),
        "[Desktop Entry]\nType=Application\nName=TrueApp\nExec=/bin/true\n",
    )
    .unwrap();

    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&AppsPlugin::with_dirs(vec![apps_dir]))
        .await
        .unwrap();
    runtime.activate_all_plugins().await;

    let snapshot = SearchInputSnapshot::text("true".to_string(), InputSource::Manual);
    let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
    let items = runtime.search_providers(&context).await;
    let app = items
        .iter()
        .find(|item| item.title == "TrueApp")
        .unwrap_or_else(|| panic!("missing TrueApp, got {items:#?}"));

    let source = app.source.as_ref().expect("app result must carry source");
    assert_eq!(source.provider_id, "flick.builtin.apps.provider");
    assert_eq!(source.title, "应用");
    let execution = app.execution.as_ref().expect("app row must be executable");
    assert_eq!(
        execution.parent_action_id.as_str(),
        "flick.builtin.apps.search"
    );
    assert_eq!(execution.item_id, "app:true");
}

/// 端到端：Provider 返回 Execution 项，激活时交给父 Action 启动进程。
#[tokio::test]
async fn apps_execution_item_activates_through_runtime() {
    use flick_builtins::apps::AppsPlugin;
    use flick_domain::{
        ActionId, ExecutionEventKind, InputContext, InputSource, QueryGeneration,
        SearchInputSnapshot,
    };

    let dir = tempfile::tempdir().unwrap();
    let apps_dir = dir.path().join("applications");
    std::fs::create_dir_all(&apps_dir).unwrap();
    std::fs::write(
        apps_dir.join("true.desktop"),
        "[Desktop Entry]\nType=Application\nName=TrueApp\nExec=/bin/true\n",
    )
    .unwrap();

    let runtime = ActionRuntime::default();
    let plugin = AppsPlugin::with_dirs(vec![apps_dir]);
    runtime.register_plugin(&plugin).await.unwrap();
    runtime.activate_all_plugins().await;

    let snapshot = SearchInputSnapshot::text("true".to_string(), InputSource::Manual);
    let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
    let items = runtime.search_providers(&context).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "TrueApp");
    let execution = items[0].execution.as_ref().expect("execution item");
    assert_eq!(execution.item_id, "app:true");

    let outcome = runtime
        .execution_event(
            ActionId::from_static("flick.builtin.apps.search"),
            &execution.item_id,
            ExecutionEventKind::Activate,
            flick_domain::ActionInput::none(),
        )
        .await
        .expect("activation outcome");
    assert!(matches!(
        outcome,
        flick_domain::ActionOutcome::Notice { .. }
    ));
}
