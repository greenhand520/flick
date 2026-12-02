//! 插件页与插件行搜索的端到端契约测试。

use std::sync::Arc;

use flick_domain::{
    ActionId, ActionInput, ActionRequest, ActionOutcome, Deadline, InputSource,
    InvocationId, PLUGIN_PAGE_BROWSE_ACTION_ID, PLUGIN_PAGE_OPEN_ACTION_ID, PluginManifest,
    SearchInputSnapshot, SurfaceNode,
};
use flick_runtime::ActionRuntime;

/// 建一个注册好全部内置插件、并记录一份目录快照的运行时。
async fn runtime() -> ActionRuntime {
    let runtime = ActionRuntime::default();
    flick_builtins::register_builtin(&runtime)
        .await
        .expect("builtin registration succeeds");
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

/// 收集所有节点的文本，便于断言内容包含什么。
fn flat_text(nodes: &[SurfaceNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            SurfaceNode::Section { title, children, .. } => {
                if let Some(title) = title {
                    out.push_str(title);
                }
                out.push_str(&flat_text(children));
            }
            SurfaceNode::Row { children, .. } | SurfaceNode::Column { children, .. } => {
                out.push_str(&flat_text(children));
            }
            SurfaceNode::Heading { text, .. } | SurfaceNode::Text { text, .. } => {
                out.push_str(text);
            }
            SurfaceNode::KeyValue { key, value, .. } => {
                out.push_str(key);
                out.push_str(value);
            }
            SurfaceNode::Badge { text, .. } => out.push_str(text),
            SurfaceNode::List { items, .. } => {
                for item in items {
                    out.push_str(&item.title);
                }
            }
            _ => {}
        }
    }
    out
}

#[tokio::test]
async fn open_action_lists_contributions_of_requested_plugin() {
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
    let text = flat_text(&open.content.body);
    // 插件基本信息与三类贡献的标题都应出现。
    assert!(text.contains("应用搜索"), "content: {text}");
    assert!(text.contains("flick.builtin.apps"), "content: {text}");
    assert!(text.contains("动作（1）"), "content: {text}");
    assert!(text.contains("搜索 Provider（1）"), "content: {text}");
    assert!(text.contains("Surface（0）"), "content: {text}");
}

#[tokio::test]
async fn browse_action_lists_only_actions() {
    let runtime = runtime().await;
    let outcome = runtime
        .invoke(request(PLUGIN_PAGE_BROWSE_ACTION_ID, "flick.builtin.apps"))
        .await;
    let flick_domain::InvokeOutcome::SurfaceOpened(open) = outcome else {
        panic!("expected SurfaceOpened");
    };
    let text = flat_text(&open.content.body);
    assert!(text.contains("应用搜索 的动作"), "content: {text}");
    assert!(text.contains("动作"), "content: {text}");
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
    let context = flick_domain::InputContext::from_snapshot(
        flick_domain::QueryGeneration::INITIAL,
        &snapshot,
    );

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
async fn plugin_page_manifest_declares_surface() {
    let runtime = Arc::new(runtime().await);
    let manifests: Vec<PluginManifest> = runtime.plugin_manifests().await;
    let page = manifests
        .iter()
        .find(|manifest| manifest.id == "flick.builtin.plugin_page")
        .expect("plugin page registered");
    assert!(page.surfaces.iter().any(|surface| surface.id == "flick.plugin.page"));
}

#[tokio::test]
async fn open_surface_by_target_renders_page_and_supports_scoped_search() {
    let runtime = runtime().await;
    let mut params = std::collections::BTreeMap::new();
    params.insert("plugin_id".to_string(), "flick.builtin.apps".to_string());

    let open = runtime
        .open_surface("flick.builtin.plugin_page", "flick.plugin.page", &params)
        .await
        .expect("surface opens");
    assert!(flat_text(&open.content.body).contains("应用搜索"));

    let filtered = runtime
        .surface_event(
            open.session_id,
            flick_domain::SurfaceEventKind::SearchChanged {
                text: "应用".to_string(),
            },
        )
        .await
        .expect("search event handled");
    let filtered = match filtered {
        flick_domain::SurfaceReply::Content(content) => content,
        other => panic!("expected content reply, got {other:?}"),
    };
    let text = flat_text(&filtered.body);
    assert!(text.contains("动作（1）"), "content: {text}");
}

#[tokio::test]
async fn unknown_surface_is_rejected() {
    let runtime = runtime().await;
    let params = std::collections::BTreeMap::new();
    assert!(runtime
        .open_surface("flick.builtin.plugin_page", "flick.unknown.page", &params)
        .await
        .is_err());
}
