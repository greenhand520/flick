//! 网页搜索内置插件：搜索引擎与网站入口。
//!
//! 三个部件：
//!
//! - [`config`]：内置引擎/网站表、设置键、URL 模板渲染（纯函数，读设置快照）。
//! - [`action`]：两个 `Internal` 动作——按引擎搜索、打开网站。同一个动作靠
//!   `input.fields` 里的 `engine`/`site` 覆盖全部条目，缺参时返回
//!   `NeedsInput`，面板据此进入补参模式并在输入框左侧显示作用域名称（图标
//!   取插件注册时声明的 `icon`，不由动作返回）。
//! - [`provider`]：两个搜索来源，把引擎与网站变成可点即用的结果行。
//!
//! 动作是 `Internal` 的：能被结果行调用，但不会出现在 Flick 的动作搜索结果里
//! ——搜索入口只由 Provider 的结果行提供，避免同一入口出现两次。

pub mod action;
pub mod config;
pub mod provider;

use std::sync::Arc;

use flick_domain::{PluginKind, PluginManifest, PluginProfile};
use flick_runtime::{ActionSpec, Plugin};
use flick_search::SearchProvider;

pub use action::{WEB_SEARCH_ACTION_ID, WEB_SEARCH_SITE_ACTION_ID};
pub use provider::{ENGINE_PROVIDER_ID, EnginesProvider, SITE_PROVIDER_ID, SitesProvider};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.web_search";

/// 插件图标：放大镜徽标（内联 SVG，与引擎行同构）。
pub const PLUGIN_ICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\"><rect x=\"0\" y=\"0\" width=\"24\" height=\"24\" rx=\"6\" fill=\"#4F46E5\"/><circle cx=\"11\" cy=\"10.5\" r=\"4.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\"/><line x1=\"14.6\" y1=\"14.1\" x2=\"18.4\" y2=\"17.9\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/></svg>";

/// 网页搜索插件。
pub struct WebSearchPlugin;

impl Plugin for WebSearchPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "网页搜索".into(),
            author: "Flick".into(),
            version: "2.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: Some(PLUGIN_ICON.to_string()),
            keywords: vec!["web".into(), "search".into(), "网页".into(), "搜索".into()],
            profile: PluginProfile {
                description: "内置搜索引擎与常用网站入口；输入文字后点引擎即用该文字搜索。".into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: config::settings_declarations(),
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![
            ActionSpec {
                descriptor: action::search_descriptor(),
                handler: Arc::new(action::WebSearchHandler),
            },
            ActionSpec {
                descriptor: action::site_descriptor(),
                handler: Arc::new(action::WebSiteHandler),
            },
        ]
    }

    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        provider::providers()
    }
}
