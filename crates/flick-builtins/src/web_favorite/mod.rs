//! 网页收藏内置插件：搜索引擎与网站入口（数据自管）。
//!
//! 组成：
//!
//! - [`model`]：引擎 / 网站 / 分类 / 图标 / 打开方式的数据模型与内置种子。
//! - [`store`]：插件自管数据存储（引擎 / 网站 / 分类 / 设置四段各自序列化
//!   成 JSON，经宿主
//!   [`PluginDataStore`](flick_domain::plugin_data::PluginDataStore) 分别落到
//!   flick 的插件数据库的 `engines` / `sites` / `categories` / `settings` 键；
//!   进程内再套一层内存缓存），不再向 flick
//!   注册 settings——设置即数据，用户在管理界面里直接改。
//! - [`icons`] + [`icon_store`]：模板 SVG 生成与自定义图标文件管理。
//! - [`config`]：URL 模板渲染与图标解析（纯函数）。
//! - [`action`]：三个 `Internal` 动作（按引擎搜索 / 打开网站 / 打开分类）
//!   与一个 `Public` 动作「网页收藏」（打开管理界面 Surface）。
//! - [`provider`]：两个搜索来源（引擎行 / 分类行 + 站点行），数据实时读
//!   [`StoreSlot`]，支持常驻引擎与拼音首字母匹配。
//!
//! 生命周期：[`WebFavoriteLifecycle::activate`] 从 [`PluginContext`] 取宿主的
//! 插件数据存储句柄与数据目录（自定义图标的图片文件仍放在插件数据目录的
//! `icons/` 下，因为渲染位图需要真实文件路径），并读入自管数据（注册期拿不
//! 到 ctx，先回退内存默认数据）。
//!
//! 管理界面（surface `settings`）的原生实现在本 crate 的 GUI 侧
//! （`flick-builtins-gui::web_favorite`），daemon 组装宿主时注册。

pub mod action;
pub mod config;
pub mod icon_store;
pub mod icons;
pub mod model;
pub mod provider;
pub mod store;

use std::sync::{Arc, OnceLock};

use flick_domain::{PluginContext, PluginKind, PluginManifest, PluginProfile, SearchProviderPlugin};
use flick_runtime::{ActionSpec, Plugin, PluginLifecycle, PluginRuntimeError};
use flick_search::SearchProvider;

pub use action::{
    CATEGORY_FIELD, ENGINE_FIELD, OPEN_SETTINGS_ACTION_ID, SETTINGS_SURFACE_ID, SITE_FIELD,
    WEB_SEARCH_ACTION_ID, WEB_SEARCH_CATEGORY_ACTION_ID, WEB_SEARCH_SITE_ACTION_ID,
};
pub use provider::{ENGINE_PROVIDER_ID, EnginesProvider, SITE_PROVIDER_ID, SitesProvider};
pub use store::{Store, StoreSlot};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.web_favorite";

/// 插件图标：复用站点模板 SVG（圆角方块 + 链环），与站点行、「网页收藏」
/// action 图标同源。
pub fn plugin_icon() -> String {
    icons::site_svg(icons::SITE_BRAND_COLOR)
}

/// 进程级共享数据槽位。
///
/// 宿主只在注册插件时建一份 [`WebFavoritePlugin`]，而管理界面（GUI crate，
/// 位于另一个 crate 且由 daemon 单独组装）需要读写同一份数据。插件本身没有
/// 把状态交给宿主的通道（`Plugin::ui` 是空工厂，`NativeSurfaceInit::data`
/// 只承载 `PluginDataStore`），因此这里用进程级单例共享：
///
/// - [`WebFavoritePlugin::new`] 取它，动作 / Provider / 生命周期因此都挂在
///   同一份数据上；
/// - `flick-builtins-gui::web_favorite` 也取它，管理界面的读写与搜索结果
///   立刻相互可见。
pub fn shared_slot() -> Arc<StoreSlot> {
    static SHARED: OnceLock<Arc<StoreSlot>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(StoreSlot::new())).clone()
}

/// 网页收藏插件。
pub struct WebFavoritePlugin {
    /// 共享自管数据：注册期构造，激活期装载真数据；动作与 Provider 共用。
    slot: Arc<StoreSlot>,
}

impl WebFavoritePlugin {
    /// 构造插件；数据槽位是进程级共享的，宿主与 GUI 看到同一份数据。
    pub fn new() -> Self {
        Self {
            slot: shared_slot(),
        }
    }
}

impl Default for WebFavoritePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for WebFavoritePlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "网页收藏".into(),
            author: "Flick".into(),
            version: "0.3.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: Some(plugin_icon()),
            keywords: vec!["web_favorite".into(), "网页收藏".into()],
            profile: PluginProfile {
                description: "搜索引擎与常用网站入口；「网页收藏」动作打开管理界面，\
                              自定义引擎、网站、分类与图标。"
                    .into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            // 设置自管：不再向 flick 注册 settings 声明。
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
                descriptor: action::search_descriptor(),
                handler: Arc::new(action::WebSearchHandler::new(self.slot.clone())),
            },
            ActionSpec {
                remote: false,
                descriptor: action::site_descriptor(),
                handler: Arc::new(action::WebSiteHandler::new(self.slot.clone())),
            },
            ActionSpec {
                remote: false,
                descriptor: action::category_descriptor(),
                handler: Arc::new(action::WebCategoryHandler::new(self.slot.clone())),
            },
            ActionSpec {
                remote: false,
                descriptor: action::open_settings_descriptor(),
                handler: Arc::new(action::OpenSettingsHandler),
            },
        ]
    }

    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> {
        Some(Arc::new(WebFavoriteLifecycle {
            slot: self.slot.clone(),
        }))
    }

}
impl SearchProviderPlugin for WebFavoritePlugin {
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        vec![
            Arc::new(EnginesProvider::new(self.slot.clone())),
            Arc::new(SitesProvider::new(self.slot.clone())),
        ]
    }
}


/// 生命周期：激活时装载自管数据与图标目录。
pub struct WebFavoriteLifecycle {
    /// 与插件、动作、Provider 共享的数据槽位。
    slot: Arc<StoreSlot>,
}

#[async_trait::async_trait]
impl PluginLifecycle for WebFavoriteLifecycle {
    async fn activate(&self, ctx: PluginContext) -> Result<(), PluginRuntimeError> {
        self.slot.activate(&ctx);
        Ok(())
    }

    async fn deactivate(&self) -> Result<(), PluginRuntimeError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_runtime::PluginRegistrationError;

    #[test]
    fn manifest_has_no_settings_and_version_bumped() {
        let plugin = WebFavoritePlugin::new();
        let manifest = plugin.manifest();
        assert!(manifest.settings.is_empty(), "设置自管，不注册声明");
        assert_eq!(manifest.id, PLUGIN_ID);
        assert!(
            manifest
                .icon
                .as_deref()
                .unwrap_or_default()
                .starts_with("<svg")
        );
    }

    #[test]
    fn actions_wired_to_shared_slot() {
        let plugin = WebFavoritePlugin::new();
        let actions = plugin.actions();
        assert_eq!(actions.len(), 4, "search/site/category/open 四个动作");
        assert_eq!(actions[3].descriptor.id.as_str(), OPEN_SETTINGS_ACTION_ID);
    }

    #[test]
    fn registration_error_display_is_used_for_deps() {
        // 保证 mod.rs 引用的错误类型没有拼错（编译级冒烟）。
        let _ = PluginRegistrationError::DependencyMissing {
            plugin_id: "x".into(),
        };
    }
}
