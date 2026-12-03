//! 多 Surface 注册：同一插件可为其不同 Surface 提供不同处理器。

use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionId, ConcurrencyPolicy, PluginContext, PluginKind, PluginManifest,
    PluginProfile, SurfaceContent, SurfaceEventKind, SurfaceKind, SurfacePlacement, UiSurfaceDecl,
};
use flick_runtime::{
    ActionSpec, Plugin, PluginRegistrationError, SurfaceError, SurfaceHandler, SurfaceSession,
};

#[derive(Clone, Copy)]
enum Kind {
    One,
    Two,
    Three,
    Four,
}

struct Labelled {
    kind: Kind,
}

#[async_trait]
impl SurfaceHandler for Labelled {
    async fn on_event(
        &self,
        _session: &SurfaceSession,
        _event: SurfaceEventKind,
        _ctx: PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        self.render_content()
    }
    async fn render(
        &self,
        _session: &SurfaceSession,
        _params: &std::collections::BTreeMap<String, String>,
        _ctx: PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        self.render_content()
    }
}

impl Labelled {
    fn render_content(&self) -> Result<SurfaceContent, SurfaceError> {
        let text = match self.kind {
            Kind::One => "surface one",
            Kind::Two => "surface two",
            Kind::Three => "shared a",
            Kind::Four => "shared b",
        };
        Ok(SurfaceContent {
            schema_version: 1,
            title: None,
            body: vec![flick_domain::SurfaceNode::Text {
                id: None,
                text: text.into(),
                muted: false,
            }],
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
            surfaces: vec![
                UiSurfaceDecl {
                    id: "test.two.one".into(),
                    title: "One".into(),
                    kind: SurfaceKind::Panel,
                    default_placement: SurfacePlacement::BelowSearchBox,
                    needs_search: false,
                    search_placeholder: None,
                },
                UiSurfaceDecl {
                    id: "test.two.two".into(),
                    title: "Two".into(),
                    kind: SurfaceKind::Panel,
                    default_placement: SurfacePlacement::BelowSearchBox,
                    needs_search: false,
                    search_placeholder: None,
                },
            ],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }

    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.two.v1.run"),
                "Run",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopAction),
        }]
    }

    fn surface_handlers(&self) -> Vec<(String, Arc<dyn SurfaceHandler>)> {
        vec![
            ("test.two.one".to_string(), Arc::new(Labelled { kind: Kind::One })),
            ("test.two.two".to_string(), Arc::new(Labelled { kind: Kind::Two })),
        ]
    }
}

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

#[tokio::test]
async fn each_surface_uses_its_own_handler() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime
        .register_plugin(&TwoSurfacePlugin)
        .await
        .expect("register ok");

    let params = std::collections::BTreeMap::new();
    let one = runtime
        .open_surface("test.two", "test.two.one", &params)
        .await
        .expect("one");
    let two = runtime
        .open_surface("test.two", "test.two.two", &params)
        .await
        .expect("two");

    let text = |content: &SurfaceContent| match &content.body[0] {
        flick_domain::SurfaceNode::Text { text, .. } => text.clone(),
        _ => String::new(),
    };
    assert_eq!(text(&one.content), "surface one");
    assert_eq!(text(&two.content), "surface two");
}

#[tokio::test]
async fn undeclared_surface_is_not_registered() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime.register_plugin(&TwoSurfacePlugin).await.unwrap();
    let params = std::collections::BTreeMap::new();
    assert!(runtime
        .open_surface("test.two", "test.two.three", &params)
        .await
        .is_err());
}

#[test]
fn plugin_registration_is_stable() {
    // 简单守卫：默认 `surface_handlers` 对无 Surface 的插件返回空。
    struct Empty;
    impl Plugin for Empty {
        fn manifest(&self) -> PluginManifest {
            let mut manifest = TwoSurfacePlugin.manifest();
            manifest.id = "test.empty".into();
            manifest.surfaces.clear();
            manifest
        }
        fn actions(&self) -> Vec<ActionSpec> {
            vec![ActionSpec {
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("test.empty.v1.run"),
                    "Run",
                    vec![],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopAction),
            }]
        }
    }
    assert!(Empty.surface_handlers().is_empty());
    let _: Option<PluginRegistrationError> = None;
}

/// 声明同名 Surface `shared` 的插件；两个实例用不同 id 与处理器，验证按插件解析。
struct SharedPlugin {
    id: &'static str,
    kind: Kind,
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
            surfaces: vec![UiSurfaceDecl {
                id: "shared".into(),
                title: "Shared".into(),
                kind: SurfaceKind::Panel,
                default_placement: SurfacePlacement::BelowSearchBox,
                needs_search: false,
                search_placeholder: None,
            }],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new(format!("{}.v1.run", self.id)).unwrap(),
                "Run",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopAction),
        }]
    }

    fn surface_handlers(&self) -> Vec<(String, Arc<dyn SurfaceHandler>)> {
        vec![("shared".to_string(), Arc::new(Labelled { kind: self.kind }))]
    }
}

#[tokio::test]
async fn same_surface_id_across_plugins_resolves_by_plugin_id() {
    let runtime = flick_runtime::ActionRuntime::default();
    runtime
        .register_plugin(&SharedPlugin { id: "pkg.a", kind: Kind::Three })
        .await
        .expect("register a");
    runtime
        .register_plugin(&SharedPlugin { id: "pkg.b", kind: Kind::Four })
        .await
        .expect("register b");

    let params = std::collections::BTreeMap::new();
    let a = runtime
        .open_surface("pkg.a", "shared", &params)
        .await
        .expect("a opens");
    let b = runtime
        .open_surface("pkg.b", "shared", &params)
        .await
        .expect("b opens");
    let text = |content: &SurfaceContent| match &content.body[0] {
        flick_domain::SurfaceNode::Text { text, .. } => text.clone(),
        _ => String::new(),
    };
    assert_eq!(text(&a.content), "shared a");
    assert_eq!(text(&b.content), "shared b");
}
