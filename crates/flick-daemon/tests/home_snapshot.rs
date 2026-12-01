//! 主页快照聚合的契约测试：插件排序、secret 剔除、路径四项、最近使用。

use std::sync::Arc;

use async_trait::async_trait;
use flick_application::invocation::InvocationService;
use flick_application::InMemoryUsageStore;
use flick_data::DataDirectories;
use flick_domain::*;
use flick_runtime::ActionRuntime;

#[path = "../src/home.rs"]
#[allow(dead_code)]
mod home;

/// 最小 ActionHandler，测试用。
struct NoopHandler;

#[async_trait]
impl flick_runtime::ActionHandler for NoopHandler {
    async fn invoke(
        &self,
        _request: ActionRequest,
        _context: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::Data(serde_json::json!({ "ok": true })))
    }
}

/// 构造一个带单个插件的 runtime。
async fn runtime_with_plugin() -> Arc<ActionRuntime> {
    struct DemoPlugin;

    impl flick_runtime::Plugin for DemoPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "demo.plugin".into(),
                name: "Demo".into(),
                author: "Flick".into(),
                version: "1.0.0".into(),
                kind: PluginKind::BuiltInRust,
                keywords: vec![],
                icon: None,
                profile: PluginProfile::default(),
                permissions: vec![],
                plugin_dependencies: vec![],
                settings: vec![],
                surfaces: vec![],
                supported_os: vec![],
                supported_architectures: vec![],
                needs_search: false,
                capabilities: vec![],
                capability_dependencies: vec![],
            }
        }

        fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
            vec![flick_runtime::ActionSpec {
                descriptor: ActionDescriptor::new(
                    ActionId::new("demo.plugin.run").unwrap(),
                    "Run",
                    vec!["demo".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }]
        }
    }

    let runtime = ActionRuntime::default();
    runtime.register_plugin(&DemoPlugin).await.unwrap();
    Arc::new(runtime)
}

/// 构造只落在临时目录里的数据目录。
fn temp_dirs() -> (tempfile::TempDir, DataDirectories) {
    let root = tempfile::tempdir().unwrap();
    let dirs = DataDirectories::with_roots(
        root.path().join("config"),
        root.path().join("data"),
        root.path().join("cache"),
        root.path().join("runtime"),
    );
    (root, dirs)
}

/// 快照包含插件、动作、四项路径，且插件按总占用降序。
#[tokio::test]
async fn snapshot_lists_plugins_actions_and_paths() {
    let runtime = runtime_with_plugin().await;
    let (_root, dirs) = temp_dirs();
    // 往插件数据目录写 4 字节，验证体积统计。
    let data_dir = dirs.plugin_dir("demo.plugin").unwrap();
    std::fs::write(data_dir.join("payload.bin"), b"abcd").unwrap();

    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        None,
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(InMemoryUsageStore::new()),
    );

    let snapshot = service.snapshot().await.unwrap();
    assert_eq!(snapshot.plugins.len(), 1);
    assert_eq!(snapshot.plugins[0].plugin_id, "demo.plugin");
    assert_eq!(snapshot.plugins[0].action_count, 1);
    assert_eq!(snapshot.plugins[0].size.data, 4);
    assert_eq!(snapshot.actions.len(), 1);
    assert_eq!(snapshot.actions[0].title, "Run");
    assert_eq!(snapshot.paths.len(), 4);
    assert!(snapshot.paths.iter().any(|(name, _)| name == "config"));
    assert!(snapshot.paths.iter().any(|(name, _)| name == "runtime"));
}

/// secret 声明对应的值必须从 `values` 移除，只留键名。
#[test]
fn settings_page_entry_strips_secret_values() {
    let decl = SettingDecl {
        key: "api.token".into(),
        renamed_from: None,
        label: "API Token".into(),
        description: String::new(),
        kind: SettingKind::String,
        default: None,
        secret: true,
    };
    let plain = SettingDecl {
        key: "api.endpoint".into(),
        renamed_from: None,
        label: "Endpoint".into(),
        description: String::new(),
        kind: SettingKind::String,
        default: None,
        secret: false,
    };
    let namespace = SettingNamespace::Plugin("demo.plugin".into());
    let schema = SettingSchema {
        namespace: namespace.clone(),
        declarations: vec![decl, plain],
        schema_version: 1,
    };
    let mut values = std::collections::BTreeMap::new();
    values.insert("api.token".to_string(), SettingValue::String("s3cret".into()));
    values.insert(
        "api.endpoint".to_string(),
        SettingValue::String("https://example.test".into()),
    );
    let snapshot = SettingSnapshot {
        namespace: namespace.clone(),
        revision: 3,
        values,
    };

    let entry = home::settings_page_entry(&schema, snapshot, "Demo".to_string());
    assert_eq!(entry.label, "Demo");
    assert_eq!(entry.configured, vec!["api.token".to_string()]);
    assert!(!entry.values.contains_key("api.token"));
    assert_eq!(
        entry.values.get("api.endpoint"),
        Some(&SettingValue::String("https://example.test".into()))
    );
}

/// 测试用的 `RuntimePort` 转发实现（只实现聚合路径用到的方法）。
struct StubPort(Arc<ActionRuntime>);

#[async_trait]
impl flick_application::RuntimePort for StubPort {
    // `route` 是 trait 的必需方法（其余方法都有默认实现），这里直接转发。
    async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem> {
        self.0.route(query, input_kind).await
    }

    async fn invoke(&self, request: ActionRequest) -> ActionOutcome {
        self.0.invoke(request).await
    }

    async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.0.cancel(invocation_id).await
    }

    async fn surface_event(
        &self,
        session: SurfaceSessionId,
        kind: SurfaceEventKind,
    ) -> Result<SurfaceContent, String> {
        // `ActionRuntime::surface_event` 返回 `SurfaceError`，端口约定是字符串。
        self.0.surface_event(session, kind).await.map_err(|e| e.message)
    }

    async fn surface_closed(&self, session: SurfaceSessionId) {
        self.0.surface_closed(session).await;
    }
}
