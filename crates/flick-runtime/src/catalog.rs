//! 注册表快照 → 插件目录（宿主侧，Phase 4）。
//!
//! 宿主主页通过 [`crate::ActionRuntime::catalog_snapshot`] 拿到这份快照，
//! 插件无法访问（硬约束 C3：插件不能枚举宿主已装插件）。

use std::collections::BTreeMap;

use flick_domain::{
    ActionDescriptor, ActionMetadata, IconRef, InputSchema, PluginCatalog, PluginContributions,
    PluginManifest, SearchProviderDescriptor, SurfaceDescriptor,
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
    /// 从插件清单、动作描述符与 Provider 描述构造快照。
    ///
    /// `providers` 的第一元是归属插件 id（来自 `ProviderRegistry` 的宿主记账），
    /// 第二元是 Provider 自述的描述；没有对应插件的条目被忽略。
    pub fn build<'a>(
        manifests: impl Iterator<Item = &'a PluginManifest>,
        actions: impl Iterator<Item = (&'a str, &'a ActionDescriptor)>,
        providers: impl Iterator<Item = (&'a str, &'a SearchProviderDescriptor)>,
        surfaces: Vec<(String, SurfaceDescriptor)>,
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
                    // 由下面的 surfaces 循环填充。
                    providers: Vec::new(),
                    surfaces: Vec::new(),
                },
            );
        }
        for (plugin_id, descriptor) in actions {
            if let Some(entry) = entries.get_mut(plugin_id) {
                entry.actions.push(action_metadata(descriptor));
            }
        }
        for (plugin_id, descriptor) in providers {
            if let Some(entry) = entries.get_mut(plugin_id) {
                entry.providers.push(descriptor.clone());
            }
        }
        for (plugin_id, descriptor) in surfaces {
            if let Some(entry) = entries.get_mut(&plugin_id) {
                entry.surfaces.push(descriptor);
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
        visibility: descriptor.visibility,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{PluginKind, PluginProfile};

    fn manifest(id: &str) -> PluginManifest {
        PluginManifest {
            id: id.to_string(),
            name: id.to_string(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: Vec::new(),
            icon: None,
            profile: PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            capabilities: Vec::new(),
            capability_dependencies: Vec::new(),
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn provider(id: &str) -> SearchProviderDescriptor {
        SearchProviderDescriptor {
            id: id.to_string(),
            title: id.to_string(),
            enabled_by_default: true,
            debounce_ms: 0,
            max_results: 10,
            result_view: flick_domain::SearchResultView::Grid,
        }
    }

    /// Provider 按宿主记录的 owner 分派到对应插件，其它插件不受影响。
    #[test]
    fn providers_are_dispatched_to_their_owner() {
        let manifests = vec![manifest("demo.plugin"), manifest("other.plugin")];
        let providers = vec![("demo.plugin", provider("demo.provider"))];
        let snapshot = CatalogSnapshot::build(
            manifests.iter(),
            std::iter::empty::<(&str, &ActionDescriptor)>(),
            providers.iter().map(|(owner, descriptor)| (*owner, descriptor)),
            Vec::new(),
        );

        let demo = snapshot.contributions("demo.plugin").expect("demo present");
        assert_eq!(demo.providers.len(), 1);
        assert_eq!(demo.providers[0].id, "demo.provider");

        let other = snapshot.contributions("other.plugin").expect("other present");
        assert!(other.providers.is_empty());
    }

    #[test]
    fn catalog_surfaces_come_from_native_registry() {
        let manifests = vec![manifest("demo.plugin")];
        let actions: Vec<(&str, flick_domain::ActionDescriptor)> = Vec::new();
        let providers: Vec<(&str, flick_domain::SearchProviderDescriptor)> = Vec::new();
        let surfaces = vec![(
            "demo.plugin".to_string(),
            SurfaceDescriptor {
                id: "demo.panel".into(),
                plugin_id: "demo.plugin".into(),
                title: "Demo Panel".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                searches: true,
                settings_surface: false,
            },
        )];

        let snapshot = CatalogSnapshot::build(
            manifests.iter(),
            actions.iter().map(|(id, action)| (*id, action)),
            providers.iter().map(|(id, provider)| (*id, provider)),
            surfaces,
        );

        let entry = snapshot.contributions("demo.plugin").expect("entry should exist");
        assert_eq!(entry.surfaces.len(), 1);
        assert_eq!(entry.surfaces[0].id, "demo.panel");
    }
}
