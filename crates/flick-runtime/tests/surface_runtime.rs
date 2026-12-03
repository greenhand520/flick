//! Wave A 运行时 Surface 会话测试。

use async_trait::async_trait;
use flick_domain::*;
use flick_runtime::{
    ActionHandler, ActionRuntime, ActionSpec, Plugin, SurfaceError, SurfaceHandler, SurfaceSession,
};
use std::sync::Arc;

struct OpenHandler;

#[async_trait]
impl ActionHandler for OpenHandler {
    async fn invoke(
        &self,
        _r: ActionRequest,
        _c: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::open_surface("info"))
    }
}

struct EchoSurface;

#[async_trait]
impl SurfaceHandler for EchoSurface {
    async fn on_event(
        &self,
        _session: &SurfaceSession,
        event: SurfaceEventKind,
        _ctx: flick_domain::PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        Ok(SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: Some(format!("{event:?}")),
            body: vec![],
        })
    }

    async fn render(
        &self,
        _session: &SurfaceSession,
        _params: &std::collections::BTreeMap<String, String>,
        _ctx: flick_domain::PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        Ok(SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: Some("S".into()),
            body: vec![],
        })
    }
}

struct SurfacePlugin {
    m: PluginManifest,
}

impl Plugin for SurfacePlugin {
    fn manifest(&self) -> PluginManifest {
        self.m.clone()
    }
    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new("demo.surface.open").unwrap(),
                "Open",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(OpenHandler),
        }]
    }
    fn surface_handler(&self) -> Option<Arc<dyn SurfaceHandler>> {
        Some(Arc::new(EchoSurface))
    }
}

/// 声明了 Surface 但**不提供**处理器的插件。
struct NoHandlerPlugin {
    m: PluginManifest,
    action_id: &'static str,
}

impl Plugin for NoHandlerPlugin {
    fn manifest(&self) -> PluginManifest {
        self.m.clone()
    }
    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new(self.action_id).unwrap(),
                "Open",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(OpenHandler),
        }]
    }
}

fn manifest(needs_search: bool) -> PluginManifest {
    PluginManifest {
        id: "demo.surface".into(),
        name: "Surface".into(),
        author: "Flick".into(),
        version: "1.0.0".into(),
        kind: PluginKind::BuiltInRust,
        keywords: vec![],
        icon: None,
        profile: PluginProfile::default(),
        permissions: vec![],
        plugin_dependencies: vec![],
        settings: vec![],
        surfaces: vec![UiSurfaceDecl {
            id: "info".into(),
            title: "Info".into(),
            kind: SurfaceKind::Panel,
            default_placement: SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
        }],
        supported_os: vec![],
        supported_architectures: vec![],
        needs_search,

        capabilities: vec![],
        capability_dependencies: vec![],
    }
}

async fn setup(needs_search: bool) -> ActionRuntime {
    let rt = ActionRuntime::default();
    rt.register_plugin(&SurfacePlugin {
        m: manifest(needs_search),
    })
    .await
    .unwrap();
    rt
}

async fn invoke_open(rt: &ActionRuntime) -> SurfaceOpen {
    let mut req = ActionRequest::new_echo("open");
    req.action_id = ActionId::from_static("demo.surface.open");
    match rt.invoke(req).await {
        InvokeOutcome::SurfaceOpened(open) => open,
        other => panic!("expected SurfaceOpened, got {other:?}"),
    }
}

async fn runtime_with_two_surfaces() -> ActionRuntime {
    let rt = ActionRuntime::default();
    let mut m = manifest(false);
    m.surfaces = vec![
        UiSurfaceDecl {
            id: "with-search".into(),
            title: "With".into(),
            kind: SurfaceKind::Panel,
            default_placement: SurfacePlacement::BelowSearchBox,
            needs_search: true,
            search_placeholder: Some("搜索应用…".into()),
        },
        UiSurfaceDecl {
            id: "no-search".into(),
            title: "No".into(),
            kind: SurfaceKind::Panel,
            default_placement: SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
        },
    ];
    rt.register_plugin(&SurfacePlugin { m }).await.unwrap();
    rt
}

#[tokio::test]
async fn open_surface_uses_per_surface_search_declaration() {
    let rt = runtime_with_two_surfaces().await;
    let open = rt
        .open_surface("demo.surface", "with-search", &std::collections::BTreeMap::new())
        .await
        .unwrap();
    assert!(open.needs_search);
    assert_eq!(open.search_placeholder.as_deref(), Some("搜索应用…"));

    let open2 = rt
        .open_surface("demo.surface", "no-search", &std::collections::BTreeMap::new())
        .await
        .unwrap();
    assert!(!open2.needs_search);
    assert_eq!(open2.search_placeholder, None);
}

#[tokio::test]
async fn invoke_open_surface_creates_session_with_needs_search() {
    let rt = setup(true).await;
    let open = invoke_open(&rt).await;
    assert!(open.needs_search, "needs_search should come from manifest");
    assert_eq!(open.surface_id, "info");
    let _ = open.session_id;
}

#[tokio::test]
async fn invoke_open_surface_needs_search_false_when_manifest_says_so() {
    let rt = setup(false).await;
    let open = invoke_open(&rt).await;
    assert!(!open.needs_search);
}

#[tokio::test]
async fn surface_event_routes_to_handler() {
    let rt = setup(true).await;
    let sid = invoke_open(&rt).await.session_id;
    let reply = rt
        .surface_event(
            sid,
            SurfaceEventKind::Click {
                node_id: "n".into(),
            },
        )
        .await
        .expect("event should route");
    match reply {
        flick_domain::SurfaceReply::Content(content) => {
            assert!(content.title.as_deref().unwrap_or("").contains("Click"));
        }
        other => panic!("expected content reply, got {other:?}"),
    }
}

#[tokio::test]
async fn surface_event_unknown_session_errors() {
    let rt = setup(true).await;
    let err = rt
        .surface_event(
            SurfaceSessionId::new(),
            SurfaceEventKind::Click {
                node_id: "n".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.message, "surface session not found");
}

#[tokio::test]
async fn surface_closed_is_idempotent_and_removes_session() {
    let rt = setup(true).await;
    let sid = invoke_open(&rt).await.session_id;
    rt.surface_closed(sid).await;
    // 第二次关闭不应 panic。
    rt.surface_closed(sid).await;
    // 关闭后会话已移除，事件应返回 not found。
    let err = rt
        .surface_event(
            sid,
            SurfaceEventKind::Click {
                node_id: "n".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.message, "surface session not found");
}

#[tokio::test]
async fn open_surface_outcome_carries_provider_plugin_id() {
    let rt = setup(false).await;
    let open = invoke_open(&rt).await;
    assert_eq!(open.plugin_id.as_deref(), Some("demo.surface"));
}

#[tokio::test]
async fn open_surface_backfills_plugin_display_name() {
    let rt = setup(true).await;
    let open = invoke_open(&rt).await;
    assert_eq!(
        open.params.get("__flick.plugin_name").map(String::as_str),
        Some("Surface"),
        "必须回填归属插件展示名"
    );
    assert!(open.params.get("__flick.plugin_icon").is_none());
}

#[tokio::test]
async fn open_surface_backfills_plugin_icon_when_present() {
    let rt = ActionRuntime::default();
    let mut m = manifest(true);
    m.icon = Some("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".into());
    rt.register_plugin(&SurfacePlugin { m }).await.unwrap();
    let open = invoke_open(&rt).await;
    assert_eq!(
        open.params.get("__flick.plugin_icon").map(String::as_str),
        Some("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>")
    );
}

#[tokio::test]
async fn invoke_open_surface_without_handler_returns_unknown_surface() {
    let rt = ActionRuntime::default();
    let m = manifest(false);
    rt.register_plugin(&NoHandlerPlugin {
        m,
        action_id: "demo.surface.open2",
    })
    .await
    .unwrap();
    let mut req = ActionRequest::new_echo("open");
    req.action_id = ActionId::from_static("demo.surface.open2");
    match rt.invoke(req).await {
        InvokeOutcome::Completed(ActionOutcome::Error(ActionError::UnknownSurface {
            surface_id, ..
        })) => {
            assert_eq!(surface_id, "info");
        }
        other => panic!("expected UnknownSurface error, got {other:?}"),
    }
}

#[tokio::test]
async fn open_surface_from_records_origin() {
    let rt = setup(false).await;
    let first = rt
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert_eq!(first.from_plugin_id, None);
    assert_eq!(first.from_surface_id, None);

    let second = rt
        .open_surface_from(
            Some(first.session_id),
            "demo.surface",
            "info",
            &Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(second.from_plugin_id.as_deref(), Some("demo.surface"));
    assert_eq!(second.from_surface_id.as_deref(), Some("info"));
}
