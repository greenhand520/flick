//! 注册表快照 → 插件目录（Phase 4）。
//!
//! 插件页动作通过 [`flick_domain::PluginContext::catalog`] 拿到这份快照，
//! 只读取**单个插件**的贡献，符合硬约束 C3（插件不能枚举宿主已装插件）。

use std::collections::BTreeMap;

use flick_domain::{
    ActionDescriptor, ActionMetadata, IconRef, InputSchema, PluginCatalog, PluginContributions,
    PluginManifest, SurfaceDescriptor,
};

/// 不可变的插件目录快照。
///
/// 由 [`crate::ActionRegistry::catalog_snapshot`] 在注册/依赖解析后生成，
/// 与注册表解耦，读取时不需要加锁。
#[derive(Debug, Clone, Default)]
pub struct CatalogSnapshot {
    /// 插件 id → 贡献快照。
    entries: BTreeMap<String, PluginContributions>,
}

impl CatalogSnapshot {
    /// 从插件清单与动作描述符构造快照。
    pub fn build<'a>(
        manifests: impl Iterator<Item = &'a PluginManifest>,
        actions: impl Iterator<Item = (&'a str, &'a ActionDescriptor)>,
    ) -> Self {
        let mut entries = BTreeMap::new();
        for manifest in manifests {
            entries.insert(
                manifest.id.clone(),
                PluginContributions {
                    plugin_id: manifest.id.clone(),
                    name: manifest.name.clone(),
                    version: manifest.version.clone(),
                    author: manifest.author.clone(),
                    icon: manifest.icon.clone(),
                    actions: Vec::new(),
                    // Provider 注册表尚未接入运行时；先留空，接线后在这里填充。
                    providers: Vec::new(),
                    surfaces: manifest
                        .surfaces
                        .iter()
                        .map(|decl| SurfaceDescriptor {
                            id: decl.id.clone(),
                            plugin_id: manifest.id.clone(),
                            title: decl.title.clone(),
                            kind: decl.kind,
                            placement: decl.default_placement,
                            searches: manifest.needs_search,
                        })
                        .collect(),
                },
            );
        }
        for (plugin_id, descriptor) in actions {
            if let Some(entry) = entries.get_mut(plugin_id) {
                entry.actions.push(action_metadata(descriptor));
            }
        }
        Self { entries }
    }

    /// 已收录的插件数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl PluginCatalog for CatalogSnapshot {
    fn contributions(&self, plugin_id: &str) -> Option<PluginContributions> {
        self.entries.get(plugin_id).cloned()
    }

    fn plugin_ids(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
}

/// 把执行用的 `ActionDescriptor` 转成可展示的 `ActionMetadata`。
///
/// `ActionDescriptor` 只带路由所需字段（标题/关键词/输入类型），
/// 描述、别名、分类、图标与输入 schema 暂用中性默认值。
fn action_metadata(descriptor: &ActionDescriptor) -> ActionMetadata {
    ActionMetadata {
        id: descriptor.id.clone(),
        title: descriptor.title.clone(),
        description: String::new(),
        keywords: descriptor.keywords.clone(),
        aliases: Vec::new(),
        category: None,
        icon: None::<IconRef>,
        input_schema: InputSchema::empty(),
    }
}
