//! 网页搜索内置插件：搜索引擎与网站入口。
//!
//! 三个部件：
//!
//! - [`config`]：内置引擎/网站表、设置键、URL 模板渲染（纯函数，读设置快照）。
//! - [`action`]：两个 `Internal` 动作——按引擎搜索、打开网站。同一个动作靠
//!   `input.fields` 里的 `engine`/`site` 覆盖全部条目，缺参时返回
//!   `NeedsInput`，面板据此进入补参模式并在输入框左侧显示引擎名与图标。
//! - [`provider`]：常驻的两个搜索来源，把引擎与网站变成可点即用的结果行。
//!
//! 动作是 `Internal` 的：能被结果行调用，但不会出现在 Flick 的动作搜索结果里
//! ——搜索入口只由常驻 Provider 提供，避免同一入口出现两次。

pub mod action;
pub mod config;
pub mod provider;

use std::sync::Arc;

use flick_domain::{PluginKind, PluginManifest, PluginProfile};
use flick_runtime::{ActionSpec, Plugin};
use flick_search::SearchProvider;

pub use action::{WEB_SEARCH_ACTION_ID, WEB_SEARCH_SITE_ACTION_ID};
pub use provider::{EnginesProvider, SitesProvider, ENGINE_PROVIDER_ID, SITE_PROVIDER_ID};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.web_search";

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
            icon: None,
            keywords: vec![
                "web".into(),
                "search".into(),
                "网页".into(),
                "搜索".into(),
            ],
            profile: PluginProfile {
                description: "内置搜索引擎与常用网站入口；输入文字后点引擎即用该文字搜索。"
                    .into(),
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
