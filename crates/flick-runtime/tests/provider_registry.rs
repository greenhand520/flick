//! 插件 Provider 经 `register_plugin` 收编、依赖失效注销、catalog 分派的集成测试。

use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    DependencyRequirement, InputContext, InputSource, PluginCatalog, PluginContext,
    PluginDependency, PluginKind, PluginManifest, PluginProfile, QueryGeneration,
    SearchInputSnapshot, SearchProvider, SearchProviderDescriptor, SearchProviderPlugin,
    SearchResult,
    SearchResultView,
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

/// 可配置行为的测试 Provider。
struct TestProvider {
    descriptor: SearchProviderDescriptor,
    rows: usize,
    /// `search` 的模拟耗时。
    delay: std::time::Duration,
    /// 是否在 `search` 里 panic。
    panics: bool,
}

impl TestProvider {
    fn new(id: &str, rows: usize) -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: id.to_string(),
                title: id.to_string(),
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: 10,
                result_view: SearchResultView::Grid,
            },
            rows,
            delay: std::time::Duration::ZERO,
            panics: false,
        }
    }

    fn with_enabled_by_default(mut self, enabled: bool) -> Self {
        self.descriptor.enabled_by_default = enabled;
        self
    }

    fn with_max_results(mut self, max_results: usize) -> Self {
        self.descriptor.max_results = max_results;
        self
    }

    fn with_result_view(mut self, view: SearchResultView) -> Self {
        self.descriptor.result_view = view;
        self
    }

    fn with_delay(mut self, delay: std::time::Duration) -> Self {
        self.delay = delay;
        self
    }

    fn panicking(mut self) -> Self {
        self.panics = true;
        self
    }
}

#[async_trait]
impl SearchProvider for TestProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(
        &self,
        _context: &InputContext,
        _settings: &flick_domain::ConfigSnapshot,
    ) -> Vec<SearchResult> {
        if self.panics {
            panic!("test provider panicked on purpose");
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        (0..self.rows)
            .map(|index| SearchResult {
                id: format!("{}:{index}", self.descriptor.id),
                title: format!("row {index}"),
                subtitle: None,
                icon: None,
                score: 0.5,
                entry: flick_domain::Entry::action(ActionId::from_static("demo.plugin.run")),
                group: None,
                highlight: None,
                facet: None,
                source: None,
                group_kind: flick_domain::ResultGroupKind::InputType,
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
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::new(format!("{}.run", self.manifest.id)).expect("valid action id"),
                "Run",
                vec!["run".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopHandler),
        }]
    }

}

impl SearchProviderPlugin for TestPlugin {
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
        supported_os: Vec::new(),
        supported_architectures: Vec::new(),
        capabilities: Vec::new(),
        capability_dependencies: Vec::new(),
        startup: flick_domain::PluginStartup::default(),
        actions: Vec::new(),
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
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![Arc::new(TestProvider::new("demo.provider", 2))],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    assert!(rows.iter().any(|row| row.id == "demo.provider:0"));
    assert!(rows.iter().any(|row| row.id == "demo.provider:1"));
}

#[tokio::test]
async fn disabled_by_default_provider_is_skipped() {
    // enabled_by_default=false 且无设置覆盖 → 该 provider 不参与搜索。
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![Arc::new(
                TestProvider::new("off.provider", 2).with_enabled_by_default(false),
            )],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    assert!(
        rows.iter().all(|row| row
            .source
            .as_ref()
            .map(|s| s.provider_id.as_str())
            != Some("off.provider")),
        "disabled provider must not contribute rows"
    );
}

#[tokio::test]
async fn duplicate_provider_id_rejects_second_plugin() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "first.plugin",
            vec![Arc::new(TestProvider::new("shared.provider", 1))],
        ))
        .await
        .expect("first plugin");

    let error = runtime
        .register_plugin_with_search(&plugin(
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
    let rows = runtime.search_providers(&context("hello")).await;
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
    let rows = runtime.search_providers(&context("hello")).await;
    assert!(!rows.iter().any(|row| row.id == "demo.provider:0"));
}

/// 慢 Provider 不应拖住首屏：其它 Provider 在 150ms 超时后立即可见。
#[tokio::test]
async fn slow_provider_does_not_block_others() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![
                Arc::new(TestProvider::new("fast.provider", 1)),
                Arc::new(
                    TestProvider::new("slow.provider", 1)
                        .with_delay(std::time::Duration::from_millis(1000)),
                ),
            ],
        ))
        .await
        .expect("register plugin");

    let started = std::time::Instant::now();
    let rows = runtime.search_providers(&context("hello")).await;
    let elapsed = started.elapsed();

    // 串行实现是 ~1000ms；并发实现是 150ms 超时 + 调度开销。
    // 阈值取 700ms：既能稳定区分两者，又不会在高负载机器上 flaky。
    assert!(
        elapsed < std::time::Duration::from_millis(700),
        "elapsed: {elapsed:?}"
    );
    assert!(rows.iter().any(|row| row.id == "fast.provider:0"));
    assert!(!rows.iter().any(|row| row.id == "slow.provider:0"));
}

/// 单个 Provider panic 只让自己缺席。
#[tokio::test]
async fn panicking_provider_does_not_break_others() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![
                Arc::new(TestProvider::new("good.provider", 1)),
                Arc::new(TestProvider::new("bad.provider", 1).panicking()),
            ],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    assert!(rows.iter().any(|row| row.id == "good.provider:0"));
    assert!(!rows.iter().any(|row| row.id == "bad.provider:0"));
}

/// Provider 结果按 `descriptor.max_results` 截断。
#[tokio::test]
async fn provider_results_are_truncated_to_max_results() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![Arc::new(
                TestProvider::new("many.provider", 20).with_max_results(3),
            )],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    let count = rows
        .iter()
        .filter(|row| row.id.starts_with("many.provider:"))
        .count();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn provider_results_carry_source_and_grid_comes_before_list() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![
                Arc::new(TestProvider::new("z.grid.provider", 1)),
                Arc::new(
                    TestProvider::new("a.list.provider", 1)
                        .with_result_view(SearchResultView::List),
                ),
            ],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    let provider_rows: Vec<_> = rows
        .iter()
        .filter(|row| row.source.is_some())
        .collect();
    assert_eq!(provider_rows.len(), 2);
    assert_eq!(
        provider_rows[0].source.as_ref().unwrap().provider_id,
        "z.grid.provider"
    );
    assert_eq!(
        provider_rows[0].source.as_ref().unwrap().view,
        SearchResultView::Grid
    );
    assert_eq!(
        provider_rows[1].source.as_ref().unwrap().provider_id,
        "a.list.provider"
    );
    assert_eq!(
        provider_rows[1].source.as_ref().unwrap().view,
        SearchResultView::List
    );
}

#[tokio::test]
async fn provider_results_keep_provider_order_not_completion_order() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin_with_search(&plugin(
            "demo.plugin",
            vec![
                Arc::new(
                    TestProvider::new("a.slow.provider", 1)
                        .with_delay(std::time::Duration::from_millis(80)),
                ),
                Arc::new(TestProvider::new("b.fast.provider", 1)),
            ],
        ))
        .await
        .expect("register plugin");

    let rows = runtime.search_providers(&context("hello")).await;
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| row.source.is_some())
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(ids, vec!["a.slow.provider:0", "b.fast.provider:0"]);
}
