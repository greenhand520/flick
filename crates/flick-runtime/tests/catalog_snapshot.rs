//! 校验 `ActionRuntime` 能对外暴露当前的 catalog 快照。

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    PluginCatalog, PluginContext,
};
use flick_runtime::{ActionHandler, ActionRuntime};
use std::sync::Arc;

/// 只回固定结果的最小处理器，测试用。
struct NoopHandler;

#[async_trait]
impl ActionHandler for NoopHandler {
    async fn invoke(
        &self,
        _request: ActionRequest,
        _context: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::Data(serde_json::json!({ "ok": true })))
    }
}

#[tokio::test]
async fn catalog_snapshot_reflects_registered_actions() {
    let runtime = ActionRuntime::default();
    runtime
        .register_action(
            "demo.plugin",
            ActionDescriptor::new(
                ActionId::new("demo.plugin.run").unwrap(),
                "Run",
                vec!["demo".into()],
                ConcurrencyPolicy::Parallel,
            ),
            Arc::new(NoopHandler),
        )
        .await;
    let snapshot = runtime.catalog_snapshot();
    assert_eq!(snapshot.plugin_ids(), vec!["demo.plugin".to_string()]);
    let contributions = snapshot
        .contributions("demo.plugin")
        .expect("plugin present");
    assert_eq!(contributions.actions.len(), 1);
}
