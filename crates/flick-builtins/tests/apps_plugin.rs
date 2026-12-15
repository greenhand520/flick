//! 集成测试：`register_builtin` 必须注册应用搜索插件。

use flick_builtins::register_builtin;
use flick_runtime::ActionRuntime;

/// 注册插件并收编它自带的搜索来源。
///
/// `register_plugin_with_search` 已从运行时移除（生产注册都直接用
/// `register_plugin_with_providers`）；这批测试仍要「插件自带来源」这条
/// 用法，这里留一个局部替身，不回流到运行时。
async fn register_with_search<T>(
    runtime: &ActionRuntime,
    plugin: &T,
) -> Result<(), flick_runtime::PluginRegistrationError>
where
    T: flick_runtime::Plugin + flick_domain::SearchProviderPlugin,
{
    let providers = plugin.search_providers();
    runtime
        .register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, providers)
        .await
}

#[tokio::test]
async fn register_builtin_registers_apps_plugin() {
    let runtime = ActionRuntime::default();
    register_builtin(&runtime).await;
    // apps 动作是 Internal 重执行入口（不参与关键词召回），因此不该出现在
    // `route` 候选里；注册成功的判据是插件 id 已在册且无注册失败。
    let registered = runtime.registered_plugin_ids().await;
    assert!(
        registered.iter().any(|id| id == "flick.builtin.apps"),
        "apps 插件应注册成功，实际：{registered:?}"
    );
    assert!(
        runtime.registration_failures().is_empty(),
        "注册不应有失败：{:?}",
        runtime.registration_failures()
    );
    // 确认它确实不作为搜索候选出现（Internal 动作不参与召回）。
    let route = runtime
        .route("app", flick_domain::InputType::PlainText)
        .await;
    assert!(
        !route
            .iter()
            .any(|item| item.action_id.as_str() == "flick.builtin.apps.launch")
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
                flick_domain::ActionId::from_static("flick.builtin.apps.launch"),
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
    register_with_search(&runtime, &AppsPlugin::with_dirs(vec![apps_dir]))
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
    let flick_domain::Entry::Invocation(inv) = &app.entry else {
        panic!("app row must be an invocation entry");
    };
    assert_eq!(
        inv.action_id.as_str(),
        flick_builtins::apps::APP_LAUNCH_ACTION_ID
    );
    assert_eq!(inv.item_id, "app:true");
    assert_eq!(inv.input.field("id"), Some("app:true"));
}

/// 端到端：Provider 结果行携带绑定输入，点击后由统一 invoke 启动进程。
#[tokio::test]
async fn apps_provider_row_invokes_through_runtime() {
    use flick_builtins::apps::AppsPlugin;
    use flick_domain::{
        ActionRequest, InputContext, InputSource, QueryGeneration, SearchInputSnapshot,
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
    register_with_search(&runtime, &plugin).await.unwrap();
    runtime.activate_all_plugins().await;

    let snapshot = SearchInputSnapshot::text("true".to_string(), InputSource::Manual);
    let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
    let items = runtime.search_providers(&context).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "TrueApp");
    let entry = items[0].entry.clone();
    let target = entry.into_target();
    let flick_domain::InvocationTarget::Action { action_id, input } = target else {
        panic!("App entry must map to an Action target");
    };
    let outcome = runtime
        .invoke(ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id,
            input,
            source: flick_domain::ActionSource::Ui,
            deadline: flick_domain::Deadline::from_secs(5),
        })
        .await;
    assert!(matches!(
        outcome,
        flick_domain::InvokeOutcome::Completed(flick_domain::ActionOutcome::Notice { .. })
    ));
}
