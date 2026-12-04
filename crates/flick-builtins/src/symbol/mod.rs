//! 内置「符号表情」插件：Emoji 表情与特殊符号两个动作。
//!
//! 两个动作都不接受输入，直接打开对应的原生自绘 Surface。Emoji 按分类
//! 以表格展示，点击复制，带颜色/肤色变体的条目支持下拉切换；特殊符号按
//! 分类展示，点击复制。声明式 Surface 仅作为非 GUI 宿主的回退。

pub mod emoji_data;
pub mod symbol_data;
pub mod symbol_fonts;

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    InputType, ListItem, OutputType, PluginContext, PluginKind, PluginManifest, PluginProfile,
    SurfaceContent, SurfaceKind, SurfaceNode, SurfacePlacement, UiSurfaceDecl,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.symbol";

/// Emoji 表情动作 id。
pub const EMOJI_ACTION_ID: &str = "flick.builtin.symbol.emoji";

/// 特殊符号动作 id。
pub const SYMBOL_ACTION_ID: &str = "flick.builtin.symbol.special";

/// Emoji 表情 Surface id。
pub const EMOJI_SURFACE_ID: &str = "emoji";

/// 特殊符号 Surface id。
pub const SYMBOL_SURFACE_ID: &str = "special";

/// 生成一个只列出分类的声明式回退内容。
fn fallback_content(title: &str, names: Vec<(String, String)>) -> SurfaceContent {
    SurfaceContent {
        schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
        title: Some(title.to_string()),
        body: vec![
            SurfaceNode::Heading {
                id: None,
                text: title.to_string(),
            },
            SurfaceNode::Text {
                id: None,
                text: "当前宿主不支持原生界面，请在 Flick 桌面端打开以使用表格与复制功能。".into(),
                muted: true,
            },
            SurfaceNode::List {
                id: Some("categories".into()),
                items: names
                    .into_iter()
                    .map(|(title, subtitle)| ListItem {
                        id: None,
                        title,
                        subtitle: Some(subtitle),
                        value: None,
                        badge: None,
                    })
                    .collect(),
            },
        ],
    }
}

/// Emoji 声明式分类列表。
fn emoji_fallback() -> SurfaceContent {
    let names = emoji_data::EMOJI_GROUPS
        .iter()
        .map(|(name, items)| ((*name).to_string(), format!("{} 个", items.len())))
        .collect();
    fallback_content("Emoji 表情", names)
}

/// 特殊符号声明式分类列表。
fn symbol_fallback() -> SurfaceContent {
    let names = symbol_data::SYMBOL_GROUPS
        .iter()
        .map(|(name, items)| ((*name).to_string(), format!("{} 个", items.len())))
        .collect();
    fallback_content("特殊符号", names)
}

/// Emoji 动作处理器。
pub struct EmojiHandler;

#[async_trait::async_trait]
impl ActionHandler for EmojiHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        if !matches!(request.input.kind, InputType::None) {
            return Err(ActionError::InvalidInput {
                // 错误信息使用英文，便于日志检索。
                message: "emoji action does not accept input".into(),
            });
        }
        Ok(ActionOutcome::open_surface(EMOJI_SURFACE_ID))
    }
}

/// 特殊符号动作处理器。
pub struct SymbolHandler;

#[async_trait::async_trait]
impl ActionHandler for SymbolHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        if !matches!(request.input.kind, InputType::None) {
            return Err(ActionError::InvalidInput {
                message: "special symbol action does not accept input".into(),
            });
        }
        Ok(ActionOutcome::open_surface(SYMBOL_SURFACE_ID))
    }
}

/// Emoji / 特殊符号两个 Surface 共用的处理器：按 `session.surface_id` 分派回退内容。
pub struct SymbolSurfaceHandler;

#[async_trait::async_trait]
impl flick_runtime::SurfaceHandler for SymbolSurfaceHandler {
    async fn on_event(
        &self,
        _session: &flick_runtime::SurfaceSession,
        _event: flick_domain::SurfaceEventKind,
        _ctx: PluginContext,
    ) -> Result<SurfaceContent, flick_runtime::SurfaceError> {
        // 这两个 Surface 的交互全在原生视图内完成；声明式回退仅静态展示。
        Err(flick_runtime::SurfaceError {
            message: "surface 不支持交互".into(),
        })
    }

    async fn render(
        &self,
        session: &flick_runtime::SurfaceSession,
        _params: &std::collections::BTreeMap<String, String>,
        _ctx: PluginContext,
    ) -> Result<SurfaceContent, flick_runtime::SurfaceError> {
        Ok(if session.surface_id == EMOJI_SURFACE_ID {
            emoji_fallback()
        } else {
            symbol_fallback()
        })
    }
}

/// Emoji 动作描述符。
pub fn emoji_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(EMOJI_ACTION_ID),
        "Emoji 表情",
        vec![
            "emoji".into(),
            "表情".into(),
            "符号".into(),
            "颜文字".into(),
        ],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.supported_inputs = vec![InputType::None];
    descriptor.output_types = vec![OutputType::Surface];
    descriptor
}

/// 特殊符号动作描述符。
pub fn symbol_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(SYMBOL_ACTION_ID),
        "特殊符号",
        vec![
            "symbol".into(),
            "特殊符号".into(),
            "符号".into(),
            "标点".into(),
            "箭头".into(),
        ],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.supported_inputs = vec![InputType::None];
    descriptor.output_types = vec![OutputType::Surface];
    descriptor
}

/// 符号表情插件。
pub struct SymbolPlugin;

impl Plugin for SymbolPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "符号表情".into(),
            author: "Flick".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec![
                "emoji".into(),
                "表情".into(),
                "符号".into(),
                "特殊符号".into(),
            ],
            profile: PluginProfile {
                description: "Emoji 表情与特殊符号大全，表格浏览、点击复制、支持颜色与肤色变体。"
                    .into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            surfaces: vec![
                UiSurfaceDecl {
                    id: EMOJI_SURFACE_ID.into(),
                    title: "Emoji 表情".into(),
                    kind: SurfaceKind::Panel,
                    default_placement: SurfacePlacement::BelowSearchBox,
                    needs_search: false,
                    search_placeholder: None,
                },
                UiSurfaceDecl {
                    id: SYMBOL_SURFACE_ID.into(),
                    title: "特殊符号".into(),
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

    fn surface_handler(&self) -> Option<Arc<dyn flick_runtime::SurfaceHandler>> {
        Some(Arc::new(SymbolSurfaceHandler))
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![
            ActionSpec {
                descriptor: emoji_descriptor(),
                handler: Arc::new(EmojiHandler),
            },
            ActionSpec {
                descriptor: symbol_descriptor(),
                handler: Arc::new(SymbolHandler),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_declares_two_actions_and_surfaces() {
        let manifest = SymbolPlugin.manifest();
        assert_eq!(manifest.id, PLUGIN_ID);
        assert_eq!(manifest.surfaces.len(), 2);
        assert_eq!(SymbolPlugin.actions().len(), 2);
    }

    #[test]
    fn plugin_exposes_surface_handler() {
        // 首开 Surface 需要 handler 才能渲染，缺了会返回 UnknownSurface。
        assert!(SymbolPlugin.surface_handler().is_some());
    }

    #[test]
    fn action_ids_are_namespaced() {
        for descriptor in [emoji_descriptor(), symbol_descriptor()] {
            assert!(descriptor.id.as_str().starts_with(&format!("{PLUGIN_ID}.")));
            assert_eq!(descriptor.supported_inputs, vec![InputType::None]);
        }
    }

    #[test]
    fn data_groups_are_non_empty() {
        assert!(emoji_data::EMOJI_GROUPS.len() >= 10);
        assert!(symbol_data::SYMBOL_GROUPS.len() >= 20);
        assert!(
            emoji_data::EMOJI_GROUPS
                .iter()
                .all(|(_, items)| !items.is_empty())
        );
        assert!(
            symbol_data::SYMBOL_GROUPS
                .iter()
                .all(|(_, items)| !items.is_empty())
        );
    }
}

#[cfg(test)]
mod symbol_font_tests {
    use super::symbol_data::SYMBOL_GROUPS;
    use super::symbol_fonts;

    /// 没有任何已安装字体覆盖的字符（符号页会跳过它们）。
    const ORPHANS: &[char] = &['\u{1F0AF}', '\u{1F0B0}', '\u{1F0C0}', '\u{1F0D0}'];

    #[test]
    fn every_single_char_symbol_has_a_font_family() {
        let mut missing = Vec::new();
        for (_name, items) in SYMBOL_GROUPS {
            for item in *items {
                let mut chars = item.chars();
                let Some(first) = chars.next() else { continue };
                // 多字符组合（键帽等）由 Emoji 页负责，不参与符号页字体映射。
                if chars.next().is_some() {
                    continue;
                }
                if symbol_fonts::family_for(first).is_none() && !ORPHANS.contains(&first) {
                    missing.push(first);
                }
            }
        }
        assert!(missing.is_empty(), "符号缺少字体映射: {missing:?}");
    }

    #[test]
    fn family_for_known_characters() {
        assert_eq!(symbol_fonts::family_for('。'), Some("Noto Sans CJK SC"));
        assert_eq!(symbol_fonts::family_for('\u{1D127}'), None);
    }
}

#[cfg(test)]
mod emoji_group_tests {
    use super::emoji_data::EMOJI_GROUPS;

    #[test]
    fn flags_group_exists_and_non_empty() {
        let (_, items) = EMOJI_GROUPS
            .iter()
            .find(|(name, _)| *name == "旗帜")
            .expect("应包含旗帜分类");
        assert!(items.len() >= 60, "旗帜数量过少: {}", items.len());
        assert!(items.iter().all(|item| !item.ch.is_empty()));
    }
}
