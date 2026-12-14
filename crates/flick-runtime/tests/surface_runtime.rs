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
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::new("demo.surface.open").unwrap(),
                "Open",
                vec!["kw".into()],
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
        startup: flick_domain::PluginStartup::default(),
        actions: Vec::new(),
    }
}

fn meta_with_footer(
    needs_search: bool,
    placeholder: Option<&str>,
    footer: bool,
) -> NativeSurfaceMeta {
    NativeSurfaceMeta {
        title: "Info".into(),
        kind: SurfaceKind::Panel,
        placement: SurfacePlacement::BelowSearchBox,
        needs_search,
        search_placeholder: placeholder.map(str::to_string),
        geometry: None,
        footer,
        settings_surface: false,
    }
}

fn meta(needs_search: bool, placeholder: Option<&str>) -> NativeSurfaceMeta {
    meta_with_footer(needs_search, placeholder, false)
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

/// 注册时声明的 `footer` 必须随 `SurfaceOpen` 带到外壳。
#[tokio::test]
async fn open_surface_carries_footer_flag() {
    let rt = ActionRuntime::default();
    rt.register_plugin(&SurfacePlugin { m: manifest() })
        .await
        .unwrap();
    rt.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta_with_footer(false, None, true),
    )]);
    let open = invoke_open(&rt).await;
    assert!(open.footer);
    let plain = setup(false, None)
        .await
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(!plain.footer);
}

/// 「谁画这扇窗」由插件的 `kind` 决定，且在打开 Surface 时就已定下。
///
/// 宿主靠这个标志决定是本地建视图，还是把 `OpenWindow` 投给插件进程——
/// 判错了就会去画一个本不该存在的视图。
#[tokio::test]
async fn open_surface_reports_whether_the_plugin_draws_it() {
    let embedded = ActionRuntime::default();
    embedded
        .register_plugin(&SurfacePlugin { m: manifest() })
        .await
        .unwrap();
    embedded.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta(false, None),
    )]);
    let open = embedded
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(
        !open.rendered_by_plugin,
        "进程内插件由宿主自己建视图"
    );

    // `register_plugin` 会把内置插件统一标成 `BuiltInRust`，插件自己写进
    // manifest 的 `kind` 会被覆盖——进程外插件必须显式指定 kind 注册。
    let external = ActionRuntime::default();
    external
        .register_plugin_with_kind(&SurfacePlugin { m: manifest() }, PluginKind::SubProcess)
        .await
        .unwrap();
    external.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta(false, None),
    )]);
    let open = external
        .open_surface("demo.surface", "info", &Default::default())
        .await
        .unwrap();
    assert!(
        open.rendered_by_plugin,
        "进程外插件的窗口归它自己的进程"
    );
}

/// 底栏开关与搜索框开关相互独立：两者相邻取值，换错也必须被测出来。
#[tokio::test]
async fn footer_and_needs_search_are_independent() {
    let rt = ActionRuntime::default();
    rt.register_plugin(&SurfacePlugin { m: manifest() })
        .await
        .unwrap();
    rt.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta_with_footer(true, Some("搜索…"), false),
    )]);
    let open = invoke_open(&rt).await;
    assert!(open.needs_search, "needs_search 来自 needs_search");
    assert!(!open.footer, "footer 不随 needs_search 置位");

    let rt = ActionRuntime::default();
    rt.register_plugin(&SurfacePlugin { m: manifest() })
        .await
        .unwrap();
    rt.set_native_surface_metadata(vec![(
        "demo.surface".into(),
        "info".into(),
        meta_with_footer(false, None, true),
    )]);
    let open = invoke_open(&rt).await;
    assert!(!open.needs_search);
    assert!(open.footer, "footer 不随 needs_search 归零");
}
