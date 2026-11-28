//! 插件索引：让「插件」本身成为可搜索对象，而不是把插件名摊平成它的所有动作。

use std::collections::BTreeMap;

use flick_domain::{InputContext, MatchField, PluginManifest};

use crate::score::score_plugin;

/// 插件级命中结果。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginMatch {
    /// 插件 id。
    pub plugin_id: String,
    /// 插件显示名。
    pub name: String,
    /// 插件图标（内嵌 SVG 或相对路径，可省略）。
    pub icon: Option<String>,
    /// 命中得分。
    pub score: f64,
    /// 最佳命中字段。
    pub matched_field: MatchField,
    /// 最佳命中的字符区间。
    pub matched_range: Option<(usize, usize)>,
}

/// 插件索引：插件 id → manifest，并提供按查询文本检索插件的能力。
///
/// 插件数量很少（十几个量级），因此顺序扫描即可，不做倒排索引。
/// 拼音/首字母缩写全部复用 [`crate::score`] 的匹配内核，保证与动作搜索一致。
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

    /// 用一次查询给所有插件打分，返回按分数降序排列的命中列表。
    ///
    /// 完全同分时按插件 id 升序（`BTreeMap` 的迭代顺序 + 稳定排序）。
    pub fn search_plugins(&self, context: &InputContext) -> Vec<PluginMatch> {
        let mut matched: Vec<PluginMatch> = self
            .plugins
            .values()
            .filter_map(|manifest| score_plugin(manifest, context))
            .collect();
        matched.sort_by(|left, right| right.score.total_cmp(&left.score));
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{InputSource, PluginKind, PluginProfile, SearchInputSnapshot};

    fn manifest(id: &str, name: &str, keywords: &[&str]) -> PluginManifest {
        PluginManifest {
            id: id.to_string(),
            name: name.to_string(),
            author: "Tests".to_string(),
            version: "1.0.0".to_string(),
            kind: PluginKind::BuiltInRust,
            keywords: keywords.iter().map(|word| word.to_string()).collect(),
            icon: None,
            profile: PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            surfaces: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            needs_search: false,
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }

    }

    fn context(text: &str) -> InputContext {
        let generation = flick_domain::QueryGeneration::INITIAL;
        let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
        InputContext::from_snapshot(generation, &snapshot)
    }

    #[test]
    fn indexed_plugin_matches_by_name() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps", &["launcher"]));
        let matched = index.search_plugins(&context("apps"));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].plugin_id, "demo.apps");
        assert_eq!(matched[0].name, "Apps");
        assert_eq!(matched[0].matched_field, MatchField::Name);
    }

    #[test]
    fn indexed_plugin_matches_by_keyword() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps", &["launcher"]));
        let matched = index.search_plugins(&context("launcher"));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].matched_field, MatchField::Keyword);
    }

    #[test]
    fn plugin_matches_by_chinese_pinyin_initials() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.hh", "火狐插件", &[]));
        let matched = index.search_plugins(&context("hhcj"));
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].plugin_id, "demo.hh");
    }

    #[test]
    fn removed_plugin_disappears() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps", &[]));
        index.remove("demo.apps");
        assert!(index.search_plugins(&context("apps")).is_empty());
        assert!(index.get("demo.apps").is_none());
    }

    #[test]
    fn empty_query_returns_nothing() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.apps", "Apps", &[]));
        assert!(index.search_plugins(&context("   ")).is_empty());
    }

    #[test]
    fn results_are_sorted_by_score_desc() {
        let mut index = PluginIndex::new();
        index.insert(manifest("demo.a", "Apps Store", &[]));
        index.insert(manifest("demo.b", "Apps", &[]));
        let matched = index.search_plugins(&context("apps"));
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].plugin_id, "demo.b");
    }
}
