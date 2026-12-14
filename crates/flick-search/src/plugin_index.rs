//! 插件索引：插件 id → manifest 的注册表存储。

use std::collections::BTreeMap;

use flick_domain::PluginManifest;

/// 插件索引：插件 id → manifest。
///
/// 插件数量很少（十几个量级），顺序扫描即可，不做倒排索引。
#[derive(Debug, Default, Clone)]
pub struct PluginIndex {
    plugins: BTreeMap<String, PluginManifest>,
}

impl PluginIndex {
    /// 创建一个空的插件索引。
    pub fn new() -> Self {
        Self {
            plugins: BTreeMap::new(),
        }
    }

    /// 插入或替换一个插件的 manifest。
    pub fn insert(&mut self, manifest: PluginManifest) {
        self.plugins.insert(manifest.id.clone(), manifest);
    }

    /// 移除一个插件，返回被移除的 manifest。
    pub fn remove(&mut self, plugin_id: &str) -> Option<PluginManifest> {
        self.plugins.remove(plugin_id)
    }

    /// 按插件 id 查询 manifest。
    pub fn get(&self, plugin_id: &str) -> Option<&PluginManifest> {
        self.plugins.get(plugin_id)
    }

    /// 按插件 id 升序遍历全部插件。
    pub fn iter(&self) -> impl Iterator<Item = (&String, &PluginManifest)> {
        self.plugins.iter()
    }

    /// 插件 id 列表（升序）。
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.plugins.keys()
    }

    /// 插件数量。
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// 直接暴露底层 map，供依赖解析等需要 `&BTreeMap` 的调用方复用。
    pub fn as_map(&self) -> &BTreeMap<String, PluginManifest> {
        &self.plugins
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{PluginKind, PluginProfile, PluginStartup};

    fn manifest(id: &str, name: &str) -> PluginManifest {
        PluginManifest {
            id: id.to_string(),
            name: name.to_string(),
            author: "Tests".to_string(),
            version: "1.0.0".to_string(),
            kind: PluginKind::BuiltInRust,
            keywords: Vec::new(),
            icon: None,
            profile: PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    #[test]
    fn insert_replaces_and_get_reads_back() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps"));
        index.insert(manifest("demo.apps", "Apps 2"));
        assert_eq!(index.len(), 1);
        assert_eq!(index.get("demo.apps").map(|m| m.name.as_str()), Some("Apps 2"));
    }

    #[test]
    fn remove_drops_the_manifest() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps"));
        assert!(index.remove("demo.apps").is_some());
        assert!(index.is_empty());
        assert!(index.get("demo.apps").is_none());
    }

    #[test]
    fn keys_and_as_map_are_sorted_by_plugin_id() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.b", "B"));
        index.insert(manifest("demo.a", "A"));
        let keys: Vec<&str> = index.keys().map(String::as_str).collect();
        assert_eq!(keys, ["demo.a", "demo.b"]);
        assert_eq!(index.as_map().len(), 2);
    }
}
