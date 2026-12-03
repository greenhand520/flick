use flick_runtime::{
    ActionHandler, ActionRegistry, ActionSpec, Plugin, PluginLifecycle, PluginRegistrationError,
    PluginRuntimeError, PluginUiFactory,
};

// 仅用于编译期检查 trait 存在与对象安全。
fn _assert_plugin(_p: &dyn Plugin) {}
fn _assert_lifecycle(_l: &dyn PluginLifecycle) {}
fn _assert_ui(_u: &dyn PluginUiFactory) {}

#[test]
fn plugin_traits_exist() {
    // 一个最小实现能被当作 dyn Plugin（编译即可）
    struct Dummy;
    impl Plugin for Dummy {
        fn manifest(&self) -> flick_domain::PluginManifest {
            unimplemented!()
        }
        fn actions(&self) -> Vec<ActionSpec> {
            Vec::new()
        }
    }
    let d = Dummy;
    _assert_plugin(&d);
    assert!(matches!(
        PluginRuntimeError::Cancelled,
        PluginRuntimeError::Cancelled
    ));
}

use async_trait::async_trait;
use flick_domain::*;
use std::sync::Arc;

struct NoopHandler;
#[async_trait]
impl ActionHandler for NoopHandler {
    async fn invoke(
        &self,
        _r: ActionRequest,
        _c: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::Data(serde_json::json!({"ok": true})))
    }
}

fn manifest(id: &str) -> PluginManifest {
    PluginManifest {
        id: id.into(),
        name: "P".into(),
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

fn spec(id: &str) -> ActionSpec {
    ActionSpec {
        descriptor: ActionDescriptor::new(
            ActionId::new(id).unwrap(),
            "T",
            vec!["x".into()],
            ConcurrencyPolicy::Parallel,
        ),
        handler: Arc::new(NoopHandler),
    }
}

struct P {
    m: PluginManifest,
    a: Vec<ActionSpec>,
}
impl Plugin for P {
    fn manifest(&self) -> PluginManifest {
        self.m.clone()
    }
    fn actions(&self) -> Vec<ActionSpec> {
        self.a
            .iter()
            .map(|s| ActionSpec {
                descriptor: s.descriptor.clone(),
                handler: s.handler.clone(),
            })
            .collect()
    }
}

#[test]
fn register_plugin_success() {
    let mut reg = ActionRegistry::default();
    let p = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.run")],
    };
    reg.register_plugin(&p).unwrap();
    assert!(
        reg.find_by_id(&ActionId::from_static("demo.plugin.run"))
            .is_some()
    );
}

#[test]
fn register_external_plugin_overrides_kind_to_ext_rust() {
    let mut reg = ActionRegistry::default();
    let mut m = manifest("demo.external");
    m.kind = PluginKind::BuiltInRust;
    let p = P {
        m,
        a: vec![spec("demo.external.run")],
    };
    reg.register_plugin_with_kind(&p, PluginKind::ExtRust)
        .unwrap();
    let manifests = reg.plugin_manifests();
    assert_eq!(manifests.len(), 1);
    assert_eq!(
        manifests[0].kind,
        PluginKind::ExtRust,
        "通过配置注册的外部插件必须标记为 ExtRust"
    );
}

#[test]
fn register_plugin_keeps_manifest_kind() {
    let mut reg = ActionRegistry::default();
    let p = P {
        m: manifest("demo.builtin"),
        a: vec![spec("demo.builtin.run")],
    };
    reg.register_plugin(&p).unwrap();
    assert_eq!(reg.plugin_manifests()[0].kind, PluginKind::BuiltInRust);
}

#[test]
fn register_plugin_rejects_duplicate_plugin_id() {
    let mut reg = ActionRegistry::default();
    let first = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.one")],
    };
    reg.register_plugin(&first).unwrap();

    let duplicate = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.two")],
    };
    match reg.register_plugin(&duplicate).unwrap_err() {
        PluginRegistrationError::PluginIdCollision { plugin_id } => {
            assert_eq!(plugin_id, "demo.plugin");
        }
        e => panic!("expected plugin id collision, got {e:?}"),
    }
    // 第二次注册不能产生半覆盖：旧动作仍在，新动作没有被登记。
    assert!(
        reg.find_by_id(&ActionId::from_static("demo.plugin.one"))
            .is_some()
    );
    assert!(
        reg.find_by_id(&ActionId::from_static("demo.plugin.two"))
            .is_none()
    );
}

#[test]
fn register_plugin_rejects_empty_author() {
    let mut reg = ActionRegistry::new();
    let mut m = manifest("demo.plugin");
    m.author = "   ".into();
    let p = P {
        m,
        a: vec![spec("demo.plugin.run")],
    };
    match reg.register_plugin(&p).unwrap_err() {
        PluginRegistrationError::InvalidManifest { reason } => assert!(reason.contains("author")),
        e => panic!("expected invalid manifest, got {e:?}"),
    }
}

#[test]
fn register_plugin_rejects_no_actions() {
    let mut reg = ActionRegistry::default();
    let p = P {
        m: manifest("demo.plugin"),
        a: vec![],
    };
    assert_eq!(
        reg.register_plugin(&p).unwrap_err(),
        PluginRegistrationError::NoActions
    );
}

#[test]
fn register_plugin_rejects_namespace_violation() {
    let mut reg = ActionRegistry::default();
    let p = P {
        m: manifest("demo.plugin"),
        a: vec![spec("other.thing.run")],
    };
    match reg.register_plugin(&p).unwrap_err() {
        PluginRegistrationError::NamespaceViolation { .. } => {}
        e => panic!("expected namespace violation, got {e:?}"),
    }
}

#[test]
fn register_plugin_rejects_id_collision() {
    let mut reg = ActionRegistry::default();
    // 先用低层入口占住一个 ActionId，再注册 manifest 合法的插件，
    // 这样触发的是 ActionId 冲突，而不是插件 id 重复。
    let existing = spec("demo.plugin.run");
    reg.register_action("demo.other".into(), existing.descriptor, existing.handler);
    let p = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.run")],
    };
    match reg.register_plugin(&p).unwrap_err() {
        PluginRegistrationError::IdCollision { action_id, .. } => {
            assert_eq!(action_id, "demo.plugin.run");
        }
        e => panic!("expected id collision, got {e:?}"),
    }
}

#[test]
fn register_plugin_rejects_duplicate_setting_key() {
    let mut reg = ActionRegistry::default();
    let mut m = manifest("demo.plugin");
    m.settings = vec![
        SettingDecl {
            key: "k".into(),
            renamed_from: None,
            label: "".into(),
            description: "".into(),
            kind: SettingKind::Bool,
            default: None,
            secret: false,
            unit: None,
        },
        SettingDecl {
            key: "k".into(),
            renamed_from: None,
            label: "".into(),
            description: "".into(),
            kind: SettingKind::Bool,
            default: None,
            secret: false,
            unit: None,
        },
    ];
    let p = P {
        m,
        a: vec![spec("demo.plugin.run")],
    };
    match reg.register_plugin(&p).unwrap_err() {
        PluginRegistrationError::DuplicateSettingKey { key } => assert_eq!(key, "k"),
        e => panic!("expected duplicate setting key, got {e:?}"),
    }
}

#[test]
fn register_plugin_rejects_duplicate_surface_id() {
    let mut reg = ActionRegistry::default();
    let mut m = manifest("demo.plugin");
    let surface = UiSurfaceDecl {
        id: "info".into(),
        title: "Info".into(),
        kind: SurfaceKind::Panel,
        default_placement: SurfacePlacement::BelowSearchBox,
        needs_search: false,
        search_placeholder: None,
    };
    m.surfaces = vec![surface.clone(), surface];
    let p = P {
        m,
        a: vec![spec("demo.plugin.run")],
    };
    match reg.register_plugin(&p).unwrap_err() {
        PluginRegistrationError::SurfaceIdCollision { surface_id } => {
            assert_eq!(surface_id, "info")
        }
        e => panic!("expected surface id collision, got {e:?}"),
    }
}

#[test]
fn register_plugin_allows_same_surface_id_across_plugins() {
    // Surface id 只在插件内部唯一；不同插件可各自声明同名 Surface，
    // 导航时用 `(plugin_id, surface_id)` 精确解析（见 surface_registry 的跨插件用例）。
    let mut reg = ActionRegistry::default();
    let surface = UiSurfaceDecl {
        id: "info".into(),
        title: "Info".into(),
        kind: SurfaceKind::Panel,
        default_placement: SurfacePlacement::BelowSearchBox,
        needs_search: false,
        search_placeholder: None,
    };
    let mut first = manifest("demo.one");
    first.surfaces = vec![surface.clone()];
    reg.register_plugin(&P {
        m: first,
        a: vec![spec("demo.one.run")],
    })
    .expect("first plugin should register");

    let mut second = manifest("demo.two");
    second.surfaces = vec![surface];
    reg.register_plugin(&P {
        m: second,
        a: vec![spec("demo.two.run")],
    })
    .expect("second plugin with the same surface id should also register");
}

#[tokio::test]
async fn runtime_register_plugin_routes_and_invokes() {
    let rt = flick_runtime::ActionRuntime::default();
    let p = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.run")],
    };
    rt.register_plugin(&p).await.unwrap();
    // 该测试插件以关键词 "x" 召回
    let routes = rt.route("x", InputType::PlainText).await;
    assert_eq!(routes.len(), 1);
    // 用真实 id 构造请求（new_echo 返回 Self，非 async）
    let mut req = ActionRequest::new_echo("x");
    req.action_id = ActionId::from_static("demo.plugin.run");
    let outcome = rt.invoke(req).await;
    assert!(matches!(
        outcome,
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Data(_))
    ));
}

/// 断言结果为 `Completed` 并取出内部 `ActionOutcome`。
#[allow(dead_code)]
fn completed(outcome: flick_domain::InvokeOutcome) -> ActionOutcome {
    match outcome {
        flick_domain::InvokeOutcome::Completed(outcome) => outcome,
        other => panic!("expected Completed, got {other:?}"),
    }
}
