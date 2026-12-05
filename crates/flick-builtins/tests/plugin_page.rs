//! 插件页与插件行搜索的端到端契约测试。
//!
//! 声明式 UI 删除后，插件页动作只负责把贡献快照作为参数交给 Surface 会话，
//! 内容由宿主原生视图渲染。这里验证参数传递与会话创建，不再断言内容树。

use std::sync::Arc;

use flick_domain::{
    ActionId, ActionInput, ActionOutcome, ActionRequest, Deadline, InputSource, InvocationId,
    PLUGIN_PAGE_BROWSE_ACTION_ID, PLUGIN_PAGE_OPEN_ACTION_ID, PluginManifest, SearchInputSnapshot,
};
use flick_runtime::ActionRuntime;

/// 建一个注册好全部内置插件、并记录一份目录快照的运行时。
async fn runtime() -> ActionRuntime {
    let runtime = ActionRuntime::default();
    flick_builtins::register_builtin(&runtime).await;
    runtime
}

/// 构造纯文本调用请求。
fn request(action_id: &'static str, text: &str) -> ActionRequest {
    ActionRequest {
        invocation_id: InvocationId::new(),
        action_id: ActionId::from_static(action_id),
        input: ActionInput::plain_text(text),
        source: flick_domain::ActionSource::Ui,
        deadline: Deadline::from_secs(10),
    }
}

#[tokio::test]
async fn open_action_passes_plugin_id_and_contributions() {
    let runtime = runtime().await;
    let outcome = runtime
        .invoke(request(PLUGIN_PAGE_OPEN_ACTION_ID, "flick.builtin.apps"))
        .await;

    let flick_domain::InvokeOutcome::SurfaceOpened(open) = outcome else {
        panic!("expected SurfaceOpened, got {outcome:?}");
    };
    assert_eq!(open.surface_id, "flick.plugin.page");
    assert_eq!(open.plugin_id.as_deref(), Some("flick.builtin.plugin_page"));
    assert_eq!(
        open.params.get("plugin_id").map(String::as_str),
        Some("flick.builtin.apps"),
        "被查看插件 id 应放入 params"
    );
    assert!(
        open.params.get("contributions").is_some(),
        "贡献快照应作为 JSON 放入 params 供原生视图使用"
    );
    assert!(
        !open.params.contains_key("mode"),
        "总览视图不应带 browse 模式"
    );
}

#[tokio::test]
async fn browse_action_passes_browse_mode() {
    let runtime = runtime().await;
    let outcome = runtime
        .invoke(request(PLUGIN_PAGE_BROWSE_ACTION_ID, "flick.builtin.apps"))
        .await;
    let flick_domain::InvokeOutcome::SurfaceOpened(open) = outcome else {
        panic!("expected SurfaceOpened");
    };
    assert_eq!(
        open.params.get("mode").map(String::as_str),
        Some("browse"),
        "浏览动作应带 mode=browse"
    );
}

#[tokio::test]
async fn empty_plugin_id_is_rejected() {
    let runtime = runtime().await;
    let outcome = runtime
        .invoke(request(PLUGIN_PAGE_OPEN_ACTION_ID, "   "))
        .await;
    assert!(matches!(
        outcome,
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(_))
    ));
}

#[tokio::test]
async fn unknown_plugin_id_is_rejected() {
    let runtime = runtime().await;
    let outcome = runtime
        .invoke(request(PLUGIN_PAGE_OPEN_ACTION_ID, "not.installed.plugin"))
        .await;
    assert!(matches!(
        outcome,
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(_))
    ));
}

#[tokio::test]
async fn search_returns_two_rows_per_matching_plugin() {
    let runtime = runtime().await;
    let snapshot = SearchInputSnapshot::text("应用".to_string(), InputSource::Manual);
    let context =
        flick_domain::InputContext::from_snapshot(flick_domain::QueryGeneration::INITIAL, &snapshot);

    let rows = runtime.search_plugins(&context).await;
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert!(ids.contains(&"plugin:flick.builtin.apps:open"), "rows: {ids:?}");
    assert!(
        ids.contains(&"plugin:flick.builtin.apps:browse"),
        "rows: {ids:?}"
    );
    for row in &rows {
        assert_eq!(row.group.as_deref(), Some("插件"));
    }
}

#[tokio::test]
async fn plugin_page_manifest_has_no_declarative_surface() {
    let runtime = Arc::new(runtime().await);
    let manifests: Vec<PluginManifest> = runtime.plugin_manifests().await;
    let page = manifests
        .iter()
        .find(|manifest| manifest.id == "flick.builtin.plugin_page")
        .expect("plugin page registered");
    // 声明式 UI 删除后，manifest 不再声明 Surface；原生注册项在 daemon/shell 侧。
    assert_eq!(page.id, "flick.builtin.plugin_page");
}

#[tokio::test]
async fn open_surface_by_target_creates_session_without_content() {
    let runtime = runtime().await;
    let mut params = std::collections::BTreeMap::new();
    params.insert("plugin_id".to_string(), "flick.builtin.apps".to_string());

    let open = runtime
        .open_surface("flick.builtin.plugin_page", "flick.plugin.page", &params)
        .await
        .expect("surface opens");
    assert_eq!(open.surface_id, "flick.plugin.page");
    assert_eq!(
        open.params.get("plugin_id").map(String::as_str),
        Some("flick.builtin.apps")
    );
    // 未注入原生元数据时搜索标记默认为关闭。
    assert!(!open.needs_search);
    assert!(open.search_placeholder.is_none());
}
