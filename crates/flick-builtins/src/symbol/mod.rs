//! 内置「特殊符号」插件：一个动作，按分类展示可复制字符。
//!
//! 动作不接受输入，直接打开原生自绘 Surface。声明式 Surface 回退已删除，
//! 原生视图缺失时由宿主显示统一的「页面不可用」占位。
//!
//! Emoji 已独立成 `plugins/flick-plugin-emoji`。

pub mod symbol_data;
pub mod symbol_fonts;

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    InputType, PluginContext, PluginKind, PluginManifest, PluginProfile,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};

/// 插件 id。
pub const PLUGIN_ID: &str = "flick.builtin.symbol";

/// 特殊符号动作 id。
pub const SYMBOL_ACTION_ID: &str = "flick.builtin.symbol.special";

/// 特殊符号 Surface id。
pub const SYMBOL_SURFACE_ID: &str = "special";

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
    descriptor.input_matchers = Vec::new();
    descriptor
}

/// 符号表情插件。
pub struct SymbolPlugin;

impl Plugin for SymbolPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "特殊符号".into(),
            author: "Flick".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["symbol".into(), "符号".into(), "特殊符号".into()],
            profile: PluginProfile {
                description: "特殊符号大全，按分类浏览、点击复制。".into(),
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
        vec![ActionSpec {
            remote: false,
            descriptor: symbol_descriptor(),
            handler: Arc::new(SymbolHandler),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_declares_one_action() {
        let manifest = SymbolPlugin.manifest();
        assert_eq!(manifest.id, PLUGIN_ID);
        assert_eq!(SymbolPlugin.actions().len(), 1);
    }

    #[test]
    fn action_ids_are_namespaced() {
        let descriptor = symbol_descriptor();
        assert!(descriptor.id.as_str().starts_with(&format!("{PLUGIN_ID}.")));
        assert!(descriptor.input_matchers.is_empty());
    }

    #[test]
    fn data_groups_are_non_empty() {
        assert!(symbol_data::SYMBOL_GROUPS.len() >= 20);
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
