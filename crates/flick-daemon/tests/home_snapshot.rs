//! 主页快照聚合的契约测试：四个排序契约、secret 剔除、路径四项。
//!
//! 排序契约（`HomeSnapshot` 的字段文档即规范）：
//! 1. `plugins` 按总占用降序；
//! 2. `actions` 按 `plugin_id` 再按 `title` 升序；
//! 3. `settings` 的 `core` 恒在最前，插件按 id 升序；
//! 4. `recent` 按时间降序且至多 10 条。

use std::sync::Arc;

use async_trait::async_trait;
use flick_application::InMemoryUsageStore;
use flick_application::invocation::InvocationService;
use flick_data::{
    DataDirectories, FixedMasterKeySource, MasterKey, SharedKeySource, StorageManager,
};
use flick_domain::*;
use flick_runtime::ActionRuntime;
use flick_settings::{SettingsService, core_schema};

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

/// 重执行 handler：`invoke` 从输入 `fields.item` 取 item，回 `Data({"activated": item})`；
/// 若以 `gone` 开头则回错误（模拟 item 已失效）。统一模型下不再有 `execution_event`。
struct ActivationHandler;

#[async_trait]
impl flick_runtime::ActionHandler for ActivationHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _context: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let item = request.input.field("item").unwrap_or_default().to_string();
        if item.starts_with("gone") {
            return Err(ActionError::Unavailable {
                reason: "gone".into(),
            });
        }
        Ok(ActionOutcome::Data(
            serde_json::json!({ "activated": item }),
        ))
    }
}

/// 只带一个执行项动作的插件（handler 为 `ActivationHandler`）。
struct ActivationPlugin {
    manifest: PluginManifest,
    actions: Vec<ActionDescriptor>,
}

impl flick_runtime::Plugin for ActivationPlugin {
    fn manifest(&self) -> PluginManifest {
        self.manifest.clone()
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        self.actions
            .iter()
            .map(|descriptor| flick_runtime::ActionSpec {
                remote: false,
                descriptor: descriptor.clone(),
                handler: Arc::new(ActivationHandler),
            })
            .collect()
    }
}

fn activation_plugin(action_id: &str) -> ActivationPlugin {
    ActivationPlugin {
        manifest: PluginManifest {
            id: "activation.plugin".into(),
            name: "Activation".into(),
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
        },
        actions: vec![ActionDescriptor::new(
            ActionId::new(action_id).unwrap(),
            "Activation",
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        )],
    }
}

/// 测试插件：清单与动作表直接存在结构体里，便于拼装多插件夹具。
struct TestPlugin {
    manifest: PluginManifest,
    actions: Vec<ActionDescriptor>,
}

impl flick_runtime::Plugin for TestPlugin {
    fn manifest(&self) -> PluginManifest {
        self.manifest.clone()
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        self.actions
            .iter()
            .map(|descriptor| flick_runtime::ActionSpec {
                remote: false,
                descriptor: descriptor.clone(),
                handler: Arc::new(NoopHandler),
            })
            .collect()
    }
}

/// 按 `(动作 id, 标题)` 列表构造一个插件。
fn test_plugin(id: &str, name: &str, actions: &[(&str, &str)]) -> TestPlugin {
    TestPlugin {
        manifest: PluginManifest {
            id: id.into(),
            name: name.into(),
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
        },
        actions: actions
            .iter()
            .map(|(action_id, title)| {
                ActionDescriptor::new(
                    ActionId::new(*action_id).unwrap(),
                    *title,
                    vec!["kw".into()],
                    ConcurrencyPolicy::Parallel,
                )
            })
            .collect(),
    }
}

/// 构造带三个插件的 runtime；注册顺序与 `plugins`/`actions` 的期望顺序都不同。
async fn runtime_with_plugins() -> Arc<ActionRuntime> {
    let runtime = ActionRuntime::default();
    for plugin in [
        // 注册顺序：demo → alpha → bulk；动作在插件内也故意逆序声明。
        test_plugin(
            "demo.plugin",
            "Demo",
            &[("demo.plugin.zeta", "Zeta"), ("demo.plugin.run", "Run")],
        ),
        test_plugin(
            "alpha.plugin",
            "Alpha",
            &[
                ("alpha.plugin.open", "Open"),
                ("alpha.plugin.close", "Close"),
            ],
        ),
        test_plugin(
            "bulk.plugin",
            "Bulk",
            &[
                ("bulk.plugin.06", "Item 06"),
                ("bulk.plugin.05", "Item 05"),
                ("bulk.plugin.04", "Item 04"),
                ("bulk.plugin.03", "Item 03"),
                ("bulk.plugin.02", "Item 02"),
                ("bulk.plugin.01", "Item 01"),
            ],
        ),
    ] {
        runtime.register_plugin(&plugin).await.unwrap();
    }
    Arc::new(runtime)
}

/// 构造只带一个动作 `demo.plugin.run` 的 runtime；该动作返回 `Data`。
async fn runtime_with_plugin() -> Arc<ActionRuntime> {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&test_plugin(
            "demo.plugin",
            "Demo",
            &[("demo.plugin.run", "Run")],
        ))
        .await
        .unwrap();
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

/// 构造一条字符串声明。
fn string_decl(key: &str, secret: bool) -> SettingDecl {
    SettingDecl {
        key: key.to_string(),
        renamed_from: None,
        label: key.to_string(),
        description: String::new(),
        kind: SettingKind::String,
        default: None,
        secret,
        unit: None,
    }
}

/// 构造插件命名空间的 schema。
fn plugin_schema(id: &str, declarations: Vec<SettingDecl>) -> SettingSchema {
    SettingSchema {
        namespace: SettingNamespace::Plugin(id.to_string()),
        declarations,
        schema_version: 1,
    }
}

/// 构造同时含 `core` 与两个插件命名空间的设置服务。
///
/// 注册顺序是 `core` → `demo.plugin` → `alpha.plugin`，而 `registered_namespaces()`
/// 按字符串排序会得到 `alpha.plugin`、`core`、`demo.plugin`；只有聚合层显式按
/// `SettingNamespace` 排序才能把 `core` 放回最前。
fn settings_service(dirs: &DataDirectories) -> Arc<SettingsService> {
    let keys: SharedKeySource = Arc::new(FixedMasterKeySource(MasterKey {
        key_id: "test".into(),
        bytes: [7u8; 32],
    }));
    let service = SettingsService::new(Arc::new(StorageManager::open(dirs.clone(), keys).unwrap()));
    let version = env!("CARGO_PKG_VERSION");
    service
        .register_schema(core_schema(), version, version)
        .unwrap();
    service
        .register_schema(
            plugin_schema(
                "demo.plugin",
                vec![string_decl("token", true), string_decl("endpoint", false)],
            ),
            version,
            version,
        )
        .unwrap();
    service
        .register_schema(
            plugin_schema("alpha.plugin", vec![string_decl("endpoint", false)]),
            version,
            version,
        )
        .unwrap();
    let token = SettingKey::new(
        SettingNamespace::Plugin("demo.plugin".into()),
        "token".to_string(),
    );
    service
        .set(&token, SettingValue::String("s3cret-token".into()))
        .unwrap();
    let endpoint = SettingKey::new(
        SettingNamespace::Plugin("demo.plugin".into()),
        "endpoint".to_string(),
    );
    service
        .set(
            &endpoint,
            SettingValue::String("https://example.test".into()),
        )
        .unwrap();
    Arc::new(service)
}

/// 用 10 条时间戳互不相同的记录填充使用统计；写入顺序与时间顺序无关。
fn seed_usage(usage: &InMemoryUsageStore) {
    for (action_id, used_at_secs) in [
        ("alpha.plugin.open", 1_003),
        ("demo.plugin.run", 1_009),
        ("bulk.plugin.03", 1_001),
        ("alpha.plugin.close", 1_007),
        ("demo.plugin.zeta", 1_000),
        ("bulk.plugin.01", 1_002),
        ("bulk.plugin.02", 1_004),
        ("bulk.plugin.04", 1_005),
        ("bulk.plugin.05", 1_006),
        ("bulk.plugin.06", 1_008),
    ] {
        usage.record_use_at(&ActionId::new(action_id).unwrap(), used_at_secs);
    }
}

/// 快照钉住四个排序契约，并包含插件体积、四项路径与 secret 剔除。
#[tokio::test]
async fn snapshot_pins_ordering_contracts() {
    let runtime = runtime_with_plugins().await;
    let (_root, dirs) = temp_dirs();

    // 三个插件的目录体积各不相同：alpha = 1+2+3 = 6，demo = 4，bulk = 2。
    let alpha = (
        dirs.plugin_dir("alpha.plugin").unwrap(),
        dirs.plugin_cache_dir("alpha.plugin").unwrap(),
        dirs.plugin_tmp_dir("alpha.plugin").unwrap(),
    );
    std::fs::write(alpha.0.join("data.bin"), b"a").unwrap();
    std::fs::write(alpha.1.join("cache.bin"), b"ab").unwrap();
    std::fs::write(alpha.2.join("tmp.bin"), b"abc").unwrap();
    let demo = dirs.plugin_dir("demo.plugin").unwrap();
    std::fs::write(demo.join("payload.bin"), b"abcd").unwrap();
    let bulk = dirs.plugin_dir("bulk.plugin").unwrap();
    std::fs::write(bulk.join("payload.bin"), b"ab").unwrap();

    let settings = settings_service(&dirs);
    let usage = InMemoryUsageStore::new();
    seed_usage(&usage);

    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        Some(settings),
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(usage),
    );

    let snapshot = service.snapshot().await.unwrap();

    // 契约一：插件按总占用降序（注册顺序 demo → alpha → bulk 不是这个顺序）。
    let plugin_ids: Vec<&str> = snapshot
        .plugins
        .iter()
        .map(|plugin| plugin.plugin_id.as_str())
        .collect();
    assert_eq!(plugin_ids, ["alpha.plugin", "demo.plugin", "bulk.plugin"]);
    let totals: Vec<u64> = snapshot
        .plugins
        .iter()
        .map(|plugin| plugin.size.total())
        .collect();
    assert_eq!(totals, [6, 4, 2]);
    // 数据/缓存/临时三段都要计入总量。
    assert_eq!(
        snapshot.plugins[0].size,
        PluginSize {
            data: 1,
            cache: 2,
            tmp: 3,
            body: 0,
        }
    );
    assert_eq!(
        snapshot.plugins[1].size,
        PluginSize {
            data: 4,
            cache: 0,
            tmp: 0,
            body: 0,
        }
    );
    assert_eq!(
        snapshot.plugins[2].size,
        PluginSize {
            data: 2,
            cache: 0,
            tmp: 0,
            body: 0,
        }
    );
    assert_eq!(snapshot.plugins[0].action_count, 2);
    assert_eq!(snapshot.plugins[2].action_count, 6);

    // 契约二：动作按 (plugin_id, title) 升序，与注册顺序无关。
    let actions: Vec<(&str, &str)> = snapshot
        .actions
        .iter()
        .map(|action| (action.plugin_id.as_str(), action.title.as_str()))
        .collect();
    assert_eq!(
        actions,
        [
            ("alpha.plugin", "Close"),
            ("alpha.plugin", "Open"),
            ("bulk.plugin", "Item 01"),
            ("bulk.plugin", "Item 02"),
            ("bulk.plugin", "Item 03"),
            ("bulk.plugin", "Item 04"),
            ("bulk.plugin", "Item 05"),
            ("bulk.plugin", "Item 06"),
            ("demo.plugin", "Run"),
            ("demo.plugin", "Zeta"),
        ]
    );

    // 契约三：设置 `core` 在前，插件按 id 升序。
    assert_eq!(snapshot.settings[0].namespace, SettingNamespace::Core);
    let namespaces: Vec<SettingNamespace> = snapshot
        .settings
        .iter()
        .map(|entry| entry.namespace.clone())
        .collect();
    assert_eq!(
        namespaces,
        vec![
            SettingNamespace::Core,
            SettingNamespace::Plugin("alpha.plugin".into()),
            SettingNamespace::Plugin("demo.plugin".into()),
        ]
    );
    let labels: Vec<&str> = snapshot
        .settings
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    assert_eq!(labels, ["通用", "Alpha", "Demo"]);

    // secret 值不进快照，只留键名；明文也不得出现在序列化结果里。
    let demo_entry = &snapshot.settings[2];
    assert_eq!(demo_entry.configured, vec!["token".to_string()]);
    assert!(!demo_entry.values.contains_key("token"));
    assert_eq!(
        demo_entry.values.get("endpoint"),
        Some(&SettingValue::String("https://example.test".into()))
    );
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("s3cret-token")
    );

    // 契约四：最近使用按 Action 逐条保留，再按时间降序，不按插件去重。
    assert_eq!(snapshot.recent.len(), 10);
    let recent: Vec<(&str, u64)> = snapshot
        .recent
        .iter()
        .map(|entry| (entry.action_id.as_str(), entry.used_at_secs))
        .collect();
    assert_eq!(
        recent,
        [
            ("demo.plugin.run", 1_009),
            ("bulk.plugin.06", 1_008),
            ("alpha.plugin.close", 1_007),
            ("bulk.plugin.05", 1_006),
            ("bulk.plugin.04", 1_005),
            ("bulk.plugin.02", 1_004),
            ("alpha.plugin.open", 1_003),
            ("bulk.plugin.01", 1_002),
            ("bulk.plugin.03", 1_001),
            ("demo.plugin.zeta", 1_000),
        ]
    );
    // 标题与所属插件从 catalog 解析而来。
    assert_eq!(snapshot.recent[0].title, "Run");
    assert_eq!(snapshot.recent[0].plugin_id, "demo.plugin");

    // 四个数据根路径齐备，快捷键文件缺失时为空。
    assert_eq!(snapshot.paths.len(), 4);
    for name in ["config", "data", "cache", "runtime"] {
        assert!(
            snapshot.paths.iter().any(|(entry, _)| entry == name),
            "missing path entry: {name}"
        );
    }
    assert!(snapshot.shortcuts.is_empty());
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
        unit: None,
    };
    let plain = SettingDecl {
        key: "api.endpoint".into(),
        renamed_from: None,
        label: "Endpoint".into(),
        description: String::new(),
        kind: SettingKind::String,
        default: None,
        secret: false,
        unit: None,
    };
    let namespace = SettingNamespace::Plugin("demo.plugin".into());
    let schema = SettingSchema {
        namespace: namespace.clone(),
        declarations: vec![decl, plain],
        schema_version: 1,
    };
    let mut values = std::collections::BTreeMap::new();
    values.insert(
        "api.token".to_string(),
        SettingValue::String("s3cret".into()),
    );
    values.insert(
        "api.endpoint".to_string(),
        SettingValue::String("https://example.test".into()),
    );
    let snapshot = SettingSnapshot {
        namespace: namespace.clone(),
        revision: 3,
        values,
    };

    let entry = home::settings_page_entry(&schema, snapshot, "Demo".to_string(), None);
    assert_eq!(entry.label, "Demo");
    assert_eq!(entry.configured, vec!["api.token".to_string()]);
    assert!(!entry.values.contains_key("api.token"));
    assert_eq!(
        entry.values.get("api.endpoint"),
        Some(&SettingValue::String("https://example.test".into()))
    );
    // 明文不得以任何形式出现在序列化结果里（换键名或换字段都会被这条抓住）。
    assert!(!serde_json::to_string(&entry).unwrap().contains("s3cret"));
}

/// 测试用的 `RuntimePort` 转发实现（只实现聚合路径用到的方法）。
struct StubPort(Arc<ActionRuntime>);

#[async_trait]
impl flick_application::RuntimePort for StubPort {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    // `route` 是 trait 的必需方法（其余方法都有默认实现），这里直接转发。
    async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem> {
        self.0.route(query, input_kind).await
    }

    async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        self.0.invoke(request).await
    }

    async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.0.cancel(invocation_id).await
    }


    async fn surface_closed(&self, session: SurfaceSessionId) {
        self.0.surface_closed(session).await;
    }
}

/// 主页直接执行动作会回一个 `InvocationCompleted`。
#[tokio::test]
async fn invoke_action_returns_completion() {
    let runtime = runtime_with_plugin().await;
    let (_root, dirs) = temp_dirs();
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

    let invocation_id = InvocationId::new();
    let event = service
        .invoke_entry(
            invocation_id,
            flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
                action_id: ActionId::new("demo.plugin.run").unwrap(),
                item_id: String::new(),
                input: flick_domain::ActionInput::none(),
                display: None,
            }),
        )
        .await;
    match event {
        HostToUi::InvocationCompleted {
            invocation_id: got,
            outcome,
            ..
        } => {
            assert_eq!(got, invocation_id);
            assert!(matches!(outcome, ActionOutcome::Data(_)));
        }
        other => panic!("expected InvocationCompleted, got {other:?}"),
    }
}

/// `invoke_activation` 成功时：透传句柄给插件、回 `InvocationCompleted`，
/// 且不因重建使用而报错。
#[tokio::test]
async fn invoke_entry_reactivates_item_with_handle() {
    let action_id = ActionId::new("activation.plugin.run").unwrap();
    let runtime = Arc::new(ActionRuntime::default());
    runtime
        .register_plugin(&activation_plugin("activation.plugin.run"))
        .await
        .unwrap();
    let (_root, dirs) = temp_dirs();
    let usage = Arc::new(InMemoryUsageStore::new());
    // 预置一条带句柄的最近使用记录。
    usage.record_display_at(
        &action_id,
        flick_domain::UsageDisplay {
            item_id: "engine:google".into(),
            handle: Some(
                serde_json::to_string(
                    &flick_domain::ActionInput::plain_text("rust").with_fields(
                        std::iter::once(("item".to_string(), "engine:google".to_string())).collect(),
                    ),
                )
                .unwrap(),
            ),
            title: Some("Google".into()),
            icon: None,
            plugin_id: None,
            plugin_name: None,
        },
        1_000,
    );
    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        None,
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        usage.clone(),
    );

    let invocation_id = InvocationId::new();
    let event = service
        .invoke_entry(
            invocation_id,
            flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
                action_id: action_id.clone(),
                item_id: "engine:google".into(),
                // 模拟 UI 从存储句柄还原绑定输入（field item=engine:google）。
                input: flick_domain::ActionInput::plain_text("rust").with_fields({
                    let mut f = std::collections::BTreeMap::new();
                    f.insert("item".to_string(), "engine:google".to_string());
                    f
                }),
                display: None,
            }),
        )
        .await;
    match event {
        HostToUi::InvocationCompleted {
            invocation_id: got,
            outcome: ActionOutcome::Data(value),
            ..
        } => {
            assert_eq!(got, invocation_id);
            assert_eq!(value["activated"], "engine:google");
        }
        other => panic!("expected InvocationCompleted Data, got {other:?}"),
    }
    // 成功不重复记录，也不清理原记录。
    assert!(usage
        .recent(10)
        .iter()
        .any(|r| r.action_id == action_id && r.item_id == "engine:google"));
}

/// `invoke_entry` 失效（item 已不存在）时：回错误并从最近使用里删除该条。
#[tokio::test]
async fn invoke_entry_forgets_record_when_item_is_gone() {
    let action_id = ActionId::new("activation.plugin.run").unwrap();
    let runtime = Arc::new(ActionRuntime::default());
    runtime
        .register_plugin(&activation_plugin("activation.plugin.run"))
        .await
        .unwrap();
    let (_root, dirs) = temp_dirs();
    let usage = Arc::new(InMemoryUsageStore::new());
    usage.record_display_at(
        &action_id,
        flick_domain::UsageDisplay {
            item_id: "gone:1".into(),
            handle: Some(
                serde_json::to_string(
                    &flick_domain::ActionInput::plain_text("").with_fields(
                        std::iter::once(("item".to_string(), "gone:1".to_string())).collect(),
                    ),
                )
                .unwrap(),
            ),
            title: Some("Gone".into()),
            icon: None,
            plugin_id: None,
            plugin_name: None,
        },
        1_000,
    );
    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        None,
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        usage.clone(),
    );

    let event = service
        .invoke_entry(
            InvocationId::new(),
            flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
                action_id: action_id.clone(),
                item_id: "gone:1".into(),
                input: flick_domain::ActionInput::plain_text("").with_fields({
                    let mut f = std::collections::BTreeMap::new();
                    f.insert("item".to_string(), "gone:1".to_string());
                    f
                }),
                display: None,
            }),
        )
        .await;
    assert!(matches!(
        event,
        HostToUi::InvocationCompleted {
            outcome: ActionOutcome::Error(_),
            ..
        }
    ));
    // 失效清理：记录被移除。
    assert!(
        !usage
            .recent(10)
            .iter()
            .any(|r| r.item_id == "gone:1"),
        "失效记录必须从最近使用中删除"
    );
}

/// 未初始化设置系统时写设置返回错误而不是 panic。
#[tokio::test]
async fn set_setting_without_service_is_error() {
    let rt = runtime_with_plugin().await;
    let (_root, dirs) = temp_dirs();
    let service = home::HomeService::new(
        Arc::clone(&rt),
        InvocationService::new(Arc::new(StubPort(rt))),
        None,
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(InMemoryUsageStore::new()),
    );
    let key = SettingKey::new(SettingNamespace::Core, "theme.mode");
    let error = service
        .set_setting(&key, SettingValue::Enum("dark".into()))
        .unwrap_err();
    assert_eq!(error, "settings service is not initialized");
}

/// 接了真实设置服务时，写入与重置都会落库，并各自广播一次变更。
#[test]
fn set_and_reset_setting_write_through_service() {
    let (_root, dirs) = temp_dirs();
    let settings = settings_service(&dirs);
    let mut changes = settings.subscribe();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let runtime = rt.block_on(runtime_with_plugin());
    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        Some(Arc::clone(&settings)),
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(InMemoryUsageStore::new()),
    );
    let key = SettingKey::new(SettingNamespace::Core, "theme.mode");

    // 写入后能从设置服务读回，且广播一次 `core` 变更（Task 7 依赖这条事件）。
    service
        .set_setting(&key, SettingValue::Enum("light".into()))
        .unwrap();
    let listed = settings.list("core").unwrap();
    assert_eq!(
        listed.values.get("theme.mode"),
        Some(&SettingValue::Enum("light".into()))
    );
    assert_eq!(
        changes.try_recv().unwrap().namespace,
        SettingNamespace::Core
    );

    // 重置后值消失，回到声明默认值，同样广播一次。
    service.reset_setting(&key).unwrap();
    assert!(
        !settings
            .list("core")
            .unwrap()
            .values
            .contains_key("theme.mode")
    );
    assert_eq!(
        changes.try_recv().unwrap().namespace,
        SettingNamespace::Core
    );

    // 类型不符时把设置系统的错误原文透出，而不是吞掉。
    let error = service
        .set_setting(&key, SettingValue::Enum("bogus".into()))
        .unwrap_err();
    assert!(error.contains("bogus"), "unexpected error: {error}");
}

/// 「最近使用」一行至多 10 条：12 条记录只取最新的 10 条。
#[tokio::test]
async fn recent_entries_limit_is_ten() {
    let runtime = ActionRuntime::default();
    let actions = [
        ("limit.plugin.a01", "A01"),
        ("limit.plugin.a02", "A02"),
        ("limit.plugin.a03", "A03"),
        ("limit.plugin.a04", "A04"),
        ("limit.plugin.a05", "A05"),
        ("limit.plugin.a06", "A06"),
        ("limit.plugin.a07", "A07"),
        ("limit.plugin.a08", "A08"),
        ("limit.plugin.a09", "A09"),
        ("limit.plugin.a10", "A10"),
        ("limit.plugin.a11", "A11"),
        ("limit.plugin.a12", "A12"),
    ];
    runtime
        .register_plugin(&test_plugin("limit.plugin", "Limit", &actions))
        .await
        .unwrap();
    let runtime = Arc::new(runtime);

    let (_root, dirs) = temp_dirs();
    let usage = InMemoryUsageStore::new();
    for (index, (action_id, _)) in actions.iter().enumerate() {
        usage.record_use_at(&ActionId::new(*action_id).unwrap(), 1_000 + index as u64);
    }

    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        Some(settings_service(&dirs)),
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(usage),
    );

    let entries = service.recent_entries();
    // 不再按插件去重：12 条记录取最新 10 条，同一插件的不同 Action 分别出现。
    assert_eq!(entries.len(), 10, "同插件不同 Action 必须分别出现");
    assert_eq!(entries[0].action_id.as_str(), "limit.plugin.a12");
    assert!(entries.iter().all(|entry| entry.plugin_id == "limit.plugin"));
}

/// 必需依赖缺失的插件只出现在失败区，不出现在正常插件列表。
#[tokio::test]
async fn dependency_failed_plugin_is_only_in_failure_section() {
    let runtime = ActionRuntime::default();
    let manifest = PluginManifest {
        id: "demo.dependent".into(),
        name: "Dependent".into(),
        author: "Flick".into(),
        version: "1.0.0".into(),
        kind: PluginKind::BuiltInRust,
        keywords: vec![],
        icon: None,
        profile: PluginProfile::default(),
        permissions: vec![],
        plugin_dependencies: vec![PluginDependency {
            plugin_id: "missing.plugin".into(),
            requirement: DependencyRequirement::Required,
        }],
        settings: vec![],
        supported_os: vec![],
        supported_architectures: vec![],
        capabilities: vec![],
        capability_dependencies: vec![],
        startup: flick_domain::PluginStartup::default(),
        actions: Vec::new(),
    };
    let plugin = TestPlugin {
        manifest,
        actions: vec![ActionDescriptor::new(
            ActionId::new("demo.dependent.run").unwrap(),
            "Run",
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        )],
    };
    runtime.register_plugin(&plugin).await.unwrap();
    runtime.resolve_dependencies().await;
    let runtime = Arc::new(runtime);

    let (_root, dirs) = temp_dirs();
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
    assert!(snapshot.plugins.is_empty());
    assert_eq!(snapshot.plugin_failures.len(), 1);
    assert_eq!(snapshot.plugin_failures[0].plugin_id, "demo.dependent");
    assert_eq!(snapshot.plugin_failures[0].name, "Dependent");
    assert!(snapshot.plugin_failures[0].summary.contains("缺少必需依赖"));
}

/// 主页快照必须列出内置 gnome 与首次启动写出的 example 主题。
#[tokio::test]
async fn snapshot_includes_gnome_and_example_themes() {
    let runtime = runtime_with_plugin().await;
    let (_root, dirs) = temp_dirs();
    let library = flick_settings::theme::ThemeLibrary::new(dirs.config_root().join("theme"));
    library.ensure_example().unwrap();
    let settings = settings_service(&dirs);
    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        Some(settings),
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(InMemoryUsageStore::new()),
    );
    let snapshot = service.snapshot().await.unwrap();
    let ids: Vec<&str> = snapshot
        .themes
        .iter()
        .map(|theme| theme.id.as_str())
        .collect();
    assert_eq!(ids, vec!["gnome", "example"]);
}

/// 回归（apps 最近使用重执行）：`recent_entries` 必须把 provider 结果的
/// `handle`（序列化 ActionInput，含 fields.id）透出到 `RecentEntry`，否则
/// 前端重执行时只能构造空输入，apps 会退化成「无输入」搜索分支返回空数组。
#[tokio::test]
async fn recent_entries_carry_provider_handle() {
    let action_id = ActionId::new("activation.plugin.run").unwrap();
    let runtime = Arc::new(ActionRuntime::default());
    runtime
        .register_plugin(&activation_plugin("activation.plugin.run"))
        .await
        .unwrap();
    let (_root, dirs) = temp_dirs();
    let usage = InMemoryUsageStore::new();
    let handle = serde_json::to_string(
        &flick_domain::ActionInput::plain_text("").with_fields(
            std::iter::once(("id".to_string(), "firefox".to_string())).collect(),
        ),
    )
    .unwrap();
    usage.record_display_at(
        &action_id,
        flick_domain::UsageDisplay {
            item_id: "firefox".into(),
            handle: Some(handle.clone()),
            title: Some("Firefox".into()),
            icon: None,
            plugin_id: Some("activation.plugin".into()),
            plugin_name: Some("Activation".into()),
        },
        1_000,
    );
    let service = home::HomeService::new(
        Arc::clone(&runtime),
        InvocationService::new(Arc::new(StubPort(runtime))),
        None,
        dirs,
        Arc::new(flick_data::HotkeyStore::with_path(
            tempfile::tempdir().unwrap().path().join("hotkeys.json"),
        )),
        Arc::new(usage),
    );

    let entries = service.recent_entries();
    let entry = entries
        .iter()
        .find(|e| e.action_id == action_id && e.item_id.as_deref() == Some("firefox"))
        .expect("应出现该最近使用项");
    assert_eq!(entry.handle.as_deref(), Some(handle.as_str()), "必须透出 handle");
}
