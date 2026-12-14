//! 「文件搜索」插件：搜索后端与前端分离。
//!
//! 组成：
//!
//! - [`backend`]：搜索后端抽象（[`FileSearchBackend`] 及注册表）。切换系统 /
//!   桌面环境只需要换后端：GNOME 上用 D-Bus `org.freedesktop.LocalSearch3`
//!   （[`backend::local_search`]），Windows 上接 Everything 之类只需再实现一个
//!   trait 对象并注册。
//! - [`model`]：与线协议无关的共享数据结构（[`FileHit`] 等）。
//! - [`types`]：左侧「文件类型」——按扩展名判定，支持增删改并持久化。
//! - [`query`]：类型推断、排序、结果缓存等纯逻辑。
//! - [`provider`]：输入即搜的 [`SearchProvider`](flick_runtime::SearchProvider)。
//! - [`action`]：`Internal` 动作「打开文件」与 `Public` 动作「文件搜索」
//!   （打开三栏搜索界面 Surface）。
//!
//! 界面（surface `main`）的原生实现在 GUI crate 的 `file_search` 里，
//! 与搜索共用同一份进程级状态（[`shared_state`]）。

pub mod action;
pub mod backend;
pub mod model;
pub mod provider;
pub mod query;
pub mod types;

use std::sync::{Arc, OnceLock};

use flick_domain::{PluginContext, PluginKind, PluginManifest, PluginProfile, SearchProviderPlugin};
use flick_runtime::{ActionSpec, Plugin, PluginLifecycle, PluginRuntimeError};
use flick_search::SearchProvider;

pub use action::{OPEN_ACTION_ID, OPEN_HIT_ACTION_ID, PATH_FIELD, QUERY_PARAM, SURFACE_ID};
pub use backend::{
    BackendError, BackendRegistry, FileQuery, FileSearchBackend, LocalSearchBackend, backend_slot,
    shared_backend,
};
pub use model::{FileHit, FileKind};
pub use provider::PROVIDER_ID;

/// 插件 id 的别名（GUI crate 以 `FILE_SEARCH_PLUGIN_ID` 引用，避免与其它插件
/// 的 `PLUGIN_ID` 混用）。
pub const FILE_SEARCH_PLUGIN_ID: &str = PLUGIN_ID;
pub use types::{
    ALL_TYPE_ID, FILE_MANAGER_TYPE_ID, FILE_TYPE_KEY, FileType, TypeConfig, TypeStore,
    TypeStoreSlot, shared_types,
};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.file_search";

/// 触发词：输入首词命中即视为文件搜索。
pub const KEYWORDS: [&str; 5] = ["文件", "文件搜索", "搜索文件", "文件查找", "本地搜索"];

/// 进程级共享状态：搜索界面与 Provider / 动作共用同一份后端与类型配置。
#[derive(Clone)]
pub struct SharedState {
    /// 文件类型配置（GUI 改动即时对 Provider 生效）。
    pub types: Arc<TypeStoreSlot>,
    /// 当前搜索后端（激活期探测后确定）。
    pub backend: Arc<backend::BackendSlot>,
}

/// 取进程级共享状态单例。
pub fn shared_state() -> SharedState {
    static SHARED: OnceLock<SharedState> = OnceLock::new();
    SHARED
        .get_or_init(|| SharedState {
            types: shared_types(),
            backend: backend_slot(),
        })
        .clone()
}

/// 文件搜索插件。
pub struct FileSearchPlugin {
    /// 共享状态。
    state: SharedState,
}

impl FileSearchPlugin {
    /// 构造插件；状态是进程级共享的。
    pub fn new() -> Self {
        Self {
            state: shared_state(),
        }
    }
}

impl Default for FileSearchPlugin {
    fn default() -> Self {
        Self::new()
    }
}

/// 插件图标：圆角方块 + 放大镜（蓝色）。
pub fn plugin_icon() -> String {
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
<rect x=\"0\" y=\"0\" width=\"24\" height=\"24\" rx=\"6\" fill=\"#2563EB\"/>\
<circle cx=\"11\" cy=\"10.5\" r=\"4.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\"/>\
<path d=\"M14.4 13.9 18 17.5\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
</svg>"
        .to_string()
}

impl Plugin for FileSearchPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "文件搜索".into(),
            author: "Flick".into(),
            version: "0.1.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec!["file".into(), "文件".into(), "搜索".into()],
            icon: Some(plugin_icon()),
            profile: PluginProfile {
                description: "输入即搜本地文件；「文件搜索」动作打开三栏搜索界面。\
                              搜索后端可替换（GNOME 走 LocalSearch3 D-Bus）。"
                    .into(),
                ..Default::default()
            },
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
        vec![
            ActionSpec {
                remote: false,
                descriptor: action::open_descriptor(),
                handler: Arc::new(action::OpenSearchHandler),
            },
            ActionSpec {
                remote: false,
                descriptor: action::open_hit_descriptor(),
                handler: Arc::new(action::OpenHitHandler),
            },
        ]
    }

    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> {
        Some(Arc::new(FileSearchLifecycle {
            state: self.state.clone(),
        }))
    }

}
impl SearchProviderPlugin for FileSearchPlugin {
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        vec![Arc::new(provider::FileSearchProvider::new(
            self.state.clone(),
        ))]
    }
}


/// 生命周期：激活时装载文件类型配置并探测搜索后端。
pub struct FileSearchLifecycle {
    /// 共享状态。
    state: SharedState,
}

#[async_trait::async_trait]
impl PluginLifecycle for FileSearchLifecycle {
    async fn activate(&self, ctx: PluginContext) -> Result<(), PluginRuntimeError> {
        self.state.types.activate(&ctx);
        // 探测失败不阻断插件激活：界面与 Provider 都会显式提示并支持重新探测。
        if let Err(error) = self.state.backend.activate().await {
            tracing::warn!(%error, "file_search: no backend available at activation");
        }
        Ok(())
    }

    async fn deactivate(&self) -> Result<(), PluginRuntimeError> {
        Ok(())
    }
}
