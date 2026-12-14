//! 多 Surface 注册：原生元数据按 `(plugin_id, surface_id)` 精确解析。

use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionId, ConcurrencyPolicy, NativeSurfaceMeta, PluginContext, PluginKind,
    PluginManifest, PluginProfile, SurfaceKind, SurfacePlacement,
};
use flick_runtime::{ActionSpec, Plugin};

struct NoopAction;

#[async_trait]
impl flick_runtime::ActionHandler for NoopAction {
    async fn invoke(
        &self,
        _request: flick_domain::ActionRequest,
        _ctx: PluginContext,
    ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
        Ok(flick_domain::ActionOutcome::Notice {
            message: "noop".into(),
        })
    }
}

struct TwoSurfacePlugin;

impl Plugin for TwoSurfacePlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.two".into(),
            name: "Two".into(),
            author: "test".into(),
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
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.two.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopAction),
        }]
    }
}

fn meta(title: &str, needs_search: bool) -> NativeSurfaceMeta {
    NativeSurfaceMeta {
        title: title.into(),
        kind: SurfaceKind::Panel,
        placement: SurfacePlacement::BelowSearchBox,
        needs_search,
        search_placeholder: None,
        geometry: None,
        footer: false,
        settings_surface: false,
    }
}

#[tokio::test]
async fn each_surface_uses_its_own_metadata() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime
        .register_plugin(&TwoSurfacePlugin)
        .await
        .expect("register ok");
    runtime.set_native_surface_metadata(vec![
        ("test.two".into(), "test.two.one".into(), meta("One", true)),
        ("test.two".into(), "test.two.two".into(), meta("Two", false)),
    ]);

    let params = std::collections::BTreeMap::new();
    let one = runtime
        .open_surface("test.two", "test.two.one", &params)
        .await
        .expect("one");
    let two = runtime
        .open_surface("test.two", "test.two.two", &params)
        .await
        .expect("two");

    assert!(one.needs_search);
    assert!(!two.needs_search);
    assert_eq!(one.surface_id, "test.two.one");
    assert_eq!(two.surface_id, "test.two.two");
}

#[tokio::test]
async fn metadata_lookup_is_keyed_by_plugin_and_surface() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime.set_native_surface_metadata(vec![
        ("test.two".into(), "test.two.one".into(), meta("One", true)),
    ]);

    assert!(runtime
        .native_surface_meta("test.two", "test.two.one")
        .is_some());
    assert!(runtime
        .native_surface_meta("test.two", "test.two.unknown")
        .is_none());
    assert!(runtime
        .native_surface_meta("other.plugin", "test.two.one")
        .is_none());
}

/// 声明同名 Surface `shared` 的插件；两个实例用不同 id，验证按插件解析。
struct SharedPlugin {
    id: &'static str,
}

impl Plugin for SharedPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: self.id.into(),
            name: "Shared".into(),
            author: "test".into(),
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
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::new(format!("{}.v1.run", self.id)).unwrap(),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopAction),
        }]
    }
}

#[tokio::test]
async fn same_surface_id_across_plugins_resolves_by_plugin_id() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime.register_plugin(&SharedPlugin { id: "pkg.a" }).await.unwrap();
    runtime.register_plugin(&SharedPlugin { id: "pkg.b" }).await.unwrap();
    runtime.set_native_surface_metadata(vec![
        ("pkg.a".into(), "shared".into(), meta("A", true)),
        ("pkg.b".into(), "shared".into(), meta("B", false)),
    ]);

    let params = std::collections::BTreeMap::new();
    let a = runtime
        .open_surface("pkg.a", "shared", &params)
        .await
        .expect("a opens");
    let b = runtime
        .open_surface("pkg.b", "shared", &params)
        .await
        .expect("b opens");
    assert!(a.needs_search);
    assert!(!b.needs_search);
    assert_eq!(a.plugin_id.as_deref(), Some("pkg.a"));
    assert_eq!(b.plugin_id.as_deref(), Some("pkg.b"));
}
