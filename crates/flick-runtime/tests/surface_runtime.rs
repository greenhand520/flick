//! Surface 会话运行时测试（声明式 UI 删除后：search 标记来自原生元数据）。

use async_trait::async_trait;
use flick_domain::*;
use flick_runtime::{ActionHandler, ActionRuntime, ActionSpec, Plugin};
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
}

fn manifest() -> PluginManifest {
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
        supported_os: vec![],
        supported_architectures: vec![],
        capabilities: vec![],
        capability_dependencies: vec![],
    }
}

fn meta(needs_search: bool, placeholder: Option<&str>) -> NativeSurfaceMeta {
    NativeSurfaceMeta {
        title: "Info".into(),
        kind: SurfaceKind::Panel,
        placement: SurfacePlacement::BelowSearchBox,
        needs_search,
        search_placeholder: placeholder.map(str::to_string),
        geometry: None,
    }
}

async fn setup(needs_search: bool, placeholder: Option<&str>) -> ActionRuntime {
    let rt = ActionRuntime::default();
    rt.register_plugin(&SurfacePlugin { m: manifest() })
        .await
        .unwrap();
    rt.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta(needs_search, placeholder),
    )]);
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

#[tokio::test]
async fn open_surface_uses_native_search_metadata() {
    let rt = setup(true, Some("搜索应用…")).await;
    let open = rt
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(open.needs_search);
    assert_eq!(open.search_placeholder.as_deref(), Some("搜索应用…"));

    let rt2 = setup(false, None).await;
    let open2 = rt2
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(!open2.needs_search);
    assert_eq!(open2.search_placeholder, None);
}

#[tokio::test]
async fn invoke_open_surface_creates_session_with_needs_search() {
    let rt = setup(true, None).await;
    let open = invoke_open(&rt).await;
    assert!(open.needs_search, "needs_search should come from native metadata");
    assert_eq!(open.surface_id, "info");
    let _ = open.session_id;
}

#[tokio::test]
async fn surface_closed_is_idempotent_and_removes_session() {
    let rt = setup(false, None).await;
    let sid = invoke_open(&rt).await.session_id;
    rt.surface_closed(sid).await;
    // 第二次关闭不应 panic。
    rt.surface_closed(sid).await;
    // 关闭后从该会话发起导航，来源字段应被清空（会话已不存在）。
    let second = rt
        .open_surface_from(
            Some(sid),
            "demo.surface",
            "info",
            &Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(second.from_plugin_id, None);
    assert_eq!(second.from_surface_id, None);
}

#[tokio::test]
async fn open_surface_outcome_carries_provider_plugin_id() {
    let rt = setup(false, None).await;
    let open = invoke_open(&rt).await;
    assert_eq!(open.plugin_id.as_deref(), Some("demo.surface"));
}

#[tokio::test]
async fn open_surface_backfills_surface_title() {
    let rt = setup(true, None).await;
    let open = invoke_open(&rt).await;
    assert_eq!(
        open.params
            .get(flick_domain::SURFACE_TITLE_PARAM)
            .map(String::as_str),
        Some("Info"),
        "必须回填 Surface 声明的标题"
    );
    assert!(
        open.params
            .get(flick_domain::PLUGIN_ICON_PARAM)
            .is_none()
    );
}

#[tokio::test]
async fn open_surface_backfills_plugin_icon_when_present() {
    let rt = ActionRuntime::default();
    let mut m = manifest();
    m.icon = Some("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".into());
    rt.register_plugin(&SurfacePlugin { m }).await.unwrap();
    rt.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta(false, None),
    )]);
    let open = invoke_open(&rt).await;
    assert_eq!(
        open.params
            .get(flick_domain::PLUGIN_ICON_PARAM)
            .map(String::as_str),
        Some("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>")
    );
}

#[tokio::test]
async fn open_surface_from_records_origin() {
    let rt = setup(false, None).await;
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

/// 未在原生注册表登记的 Surface 打开时，运行时通过注入的钩子发通知，
/// 会话仍然建立（外壳负责渲染占位页）。
#[tokio::test]
async fn open_missing_surface_reports_through_hook() {
    let rt = setup(false, None).await;
    let sent = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&sent);
    rt.set_notice_hook(Arc::new(move |message: &str| {
        sink.lock().unwrap().push(message.to_string());
    }));

    let open = rt
        .open_surface("demo.surface", "missing", &Default::default())
        .await
        .expect("missing surface still opens a placeholder session");
    assert_eq!(open.surface_id, "missing");

    let messages = sent.lock().unwrap().clone();
    assert_eq!(messages.len(), 1, "must report exactly once: {messages:?}");
    assert!(
        messages[0].contains("demo.surface") && messages[0].contains("missing"),
        "message must name the target: {}",
        messages[0]
    );
}

/// 已登记的 Surface 打开时不应打扰用户。
#[tokio::test]
async fn open_registered_surface_stays_quiet() {
    let rt = setup(false, None).await;
    let sent = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&sent);
    rt.set_notice_hook(Arc::new(move |message: &str| {
        sink.lock().unwrap().push(message.to_string());
    }));

    rt.open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(sent.lock().unwrap().is_empty());
}
