//! 插件 Provider 经 `register_plugin` 收编、依赖失效注销、catalog 分派的集成测试。

use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    DependencyRequirement, InputContext, InputSource, PluginCatalog, PluginContext,
    PluginDependency, PluginKind, PluginManifest, PluginProfile, QueryGeneration,
    SearchInputSnapshot, SearchProvider, SearchProviderDescriptor, SearchResult,
};
use flick_runtime::{ActionHandler, ActionRuntime, ActionSpec, Plugin};

/// 返回固定结果的最小动作处理器。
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

/// 返回 `rows` 条结果的测试 Provider。
struct TestProvider {
    descriptor: SearchProviderDescriptor,
    rows: usize,
}

impl TestProvider {
    fn new(id: &str, rows: usize) -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: id.to_string(),
                title: id.to_string(),
                trigger: None,
                debounce_ms: 0,
                max_results: 10,
            },
            rows,
        }
    }
}

#[async_trait]
impl SearchProvider for TestProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(&self, _context: &InputContext) -> Vec<SearchResult> {
        (0..self.rows)
            .map(|index| SearchResult {
                id: format!("{}:{index}", self.descriptor.id),
                title: format!("row {index}"),
                subtitle: None,
                icon: None,
                score: 0.5,
                target: flick_domain::InvocationTarget::action(ActionId::from_static(
                    "demo.plugin.run",
                )),
                group: None,
                highlight: None,
                execution: None,
                facet: None,
            })
            .collect()
    }
}

/// 只提供一个动作与若干 Provider 的测试插件。
struct TestPlugin {
    manifest: PluginManifest,
    providers: Vec<Arc<dyn SearchProvider>>,
}

impl Plugin for TestPlugin {
    fn manifest(&self) -> PluginManifest {
        self.manifest.clone()
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new(format!("{}.run", self.manifest.id)).expect("valid action id"),
                "Run",
                vec!["run".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopHandler),
        }]
    }

    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        self.providers.clone()
    }
}

/// 构造一个最小插件 manifest，可指定依赖。
fn manifest(id: &str, dependencies: Vec<(&str, DependencyRequirement)>) -> PluginManifest {
    PluginManifest {
        id: id.to_string(),
        name: id.to_string(),
        author: "Flick".into(),
        version: "1.0.0".into(),
        kind: PluginKind::BuiltInRust,
        keywords: Vec::new(),
        icon: None,
        profile: PluginProfile::default(),
        permissions: Vec::new(),
        plugin_dependencies: dependencies
            .into_iter()
            .map(|(plugin_id, requirement)| PluginDependency {
                plugin_id: plugin_id.to_string(),
                requirement,
            })
            .collect(),
        settings: Vec::new(),
        surfaces: Vec::new(),
        supported_os: Vec::new(),
        supported_architectures: Vec::new(),
        needs_search: false,
        capabilities: Vec::new(),
        capability_dependencies: Vec::new(),
    }
}

fn plugin(id: &str, providers: Vec<Arc<dyn SearchProvider>>) -> TestPlugin {
    TestPlugin {
        manifest: manifest(id, Vec::new()),
        providers,
    }
}

fn context(text: &str) -> InputContext {
    let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
    InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot)
}

#[tokio::test]
async fn plugin_providers_are_registered_and_searchable() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&plugin(
            "demo.plugin",
            vec![Arc::new(TestProvider::new("demo.provider", 2))],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_plugins(&context("hello")).await;
    assert!(rows.iter().any(|row| row.id == "demo.provider:0"));
    assert!(rows.iter().any(|row| row.id == "demo.provider:1"));
}

#[tokio::test]
async fn duplicate_provider_id_rejects_second_plugin() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&plugin(
            "first.plugin",
            vec![Arc::new(TestProvider::new("shared.provider", 1))],
        ))
        .await
        .expect("first plugin");

    let error = runtime
        .register_plugin(&plugin(
            "second.plugin",
            vec![Arc::new(TestProvider::new("shared.provider", 1))],
        ))
        .await
        .expect_err("duplicate provider id must be rejected");
    let reason = match error {
        flick_runtime::PluginRegistrationError::InvalidManifest { reason } => reason,
        other => panic!("expected InvalidManifest, got {other:?}"),
    };
    assert!(reason.contains("provider id already registered"), "reason: {reason}");

    // 前者仍可用：不留半注册状态。
    let rows = runtime.search_plugins(&context("hello")).await;
    assert!(rows.iter().any(|row| row.id == "shared.provider:0"));
}

#[tokio::test]
async fn provider_of_unavailable_plugin_is_unregistered() {
    let runtime = ActionRuntime::default();
    let mut plugin = plugin(
        "demo.plugin",
        vec![Arc::new(TestProvider::new("demo.provider", 1))],
    );
    plugin.manifest = manifest(
        "demo.plugin",
        vec![("missing.plugin", DependencyRequirement::Required)],
    );
    runtime.register_plugin(&plugin).await.expect("register plugin");

    let errors = runtime.resolve_dependencies().await;
    assert!(!errors.is_empty(), "必需依赖缺失应产生错误");

    let snapshot = runtime.catalog_snapshot();
    let contributions = snapshot
        .contributions("demo.plugin")
        .expect("manifest 保留以便诊断");
    assert!(
        contributions.providers.is_empty(),
        "不可用插件的 Provider 应被注销"
    );
    let rows = runtime.search_plugins(&context("hello")).await;
    assert!(!rows.iter().any(|row| row.id == "demo.provider:0"));
}
