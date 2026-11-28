//! 网页搜索插件与 Provider 的集成测试。

use flick_domain::{InputContext, InputSource, QueryGeneration, SearchInputSnapshot};

#[tokio::test]
async fn duck_trigger_produces_web_search_row() {
    let runtime = flick_runtime::ActionRuntime::default();
    flick_builtins::register_builtin(&runtime)
        .await
        .expect("内置插件注册成功");

    let snapshot = SearchInputSnapshot::text("duck rust", InputSource::Manual);
    let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
    let rows = runtime.search_plugins(&context).await;
    let web = rows
        .iter()
        .find(|row| row.id == "web:duckduckgo:search")
        .expect("应出现网页搜索行");
    assert!(web.title.contains("rust"));
}

#[tokio::test]
async fn non_trigger_query_has_no_provider_row() {
    let runtime = flick_runtime::ActionRuntime::default();
    flick_builtins::register_builtin(&runtime)
        .await
        .expect("内置插件注册成功");

    let snapshot = SearchInputSnapshot::text("rust", InputSource::Manual);
    let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
    let rows = runtime.search_plugins(&context).await;
    assert!(!rows.iter().any(|row| row.id == "web:duckduckgo:search"));
}
