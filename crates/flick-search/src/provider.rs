//! SearchProvider 注册表：动态搜索来源（应用列表、网页搜索等）的登记处。
//!
//! 这里只登记「能力」——descriptor + 实现句柄，不缓存任何结果。
//! 何时调用、并发多少、超时多久由 `flick-application` 的协调器决定。

use std::collections::BTreeMap;
use std::sync::Arc;

use flick_domain::{InputContext, SearchProviderDescriptor, SearchResult};

/// 动态搜索来源：由插件实现，返回自带调用目标的结果。
#[async_trait::async_trait]
pub trait SearchProvider: Send + Sync {
    /// Provider 的静态描述（id / 触发词 / 上限等）。
    fn descriptor(&self) -> &SearchProviderDescriptor;

    /// 执行一次搜索。实现方必须自行保证及时返回，并尊重取消语义。
    async fn search(&self, context: &InputContext) -> Vec<SearchResult>;
}

/// Provider 注册表：Provider id → 实现句柄。
#[derive(Default, Clone)]
pub struct ProviderRegistry {
    entries: BTreeMap<String, Arc<dyn SearchProvider>>,
}

impl ProviderRegistry {
    /// 创建一个空的注册表。
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// 注册一个 Provider；id 重复时返回错误且不覆盖已注册项。
    pub fn register(&mut self, provider: Arc<dyn SearchProvider>) -> Result<(), String> {
        let id = provider.descriptor().id.clone();
        if self.entries.contains_key(&id) {
            return Err(format!("provider id already registered: {id}"));
        }
        self.entries.insert(id, provider);
        Ok(())
    }

    /// 注销一个 Provider（插件卸载/禁用时调用）。
    pub fn unregister(&mut self, provider_id: &str) -> Option<Arc<dyn SearchProvider>> {
        self.entries.remove(provider_id)
    }

    /// 列出全部 Provider 描述（按 id 升序）。
    pub fn descriptors(&self) -> Vec<&SearchProviderDescriptor> {
        self.entries
            .values()
            .map(|provider| provider.descriptor())
            .collect()
    }

    /// 按插件 id 批量注销（插件禁用/卸载时调用）。
    pub fn unregister_plugin(&mut self, plugin_id: &str) {
        self.entries
            .retain(|_, provider| provider.descriptor().plugin_id != plugin_id);
    }

    /// 返回本次查询应参与的 Provider（按 id 升序，保证确定性）。
    ///
    /// - `trigger: Some(t)`：只有当查询的第一个词命中 `t`（字面或拼音/首字母）时参与；
    /// - `trigger: None`：始终参与。
    pub fn for_query(&self, context: &InputContext) -> Vec<Arc<dyn SearchProvider>> {
        let query = context.raw_text.trim();
        if query.is_empty() {
            return Vec::new();
        }
        self.entries
            .values()
            .filter(|provider| match provider.descriptor().trigger.as_deref() {
                Some(trigger) => crate::score::trigger_matches(trigger, query),
                None => true,
            })
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{InputSource, SearchInputSnapshot};

    struct StubProvider {
        descriptor: SearchProviderDescriptor,
    }

    impl StubProvider {
        fn new(id: &str, trigger: Option<&str>) -> Self {
            Self {
                descriptor: SearchProviderDescriptor {
                    id: id.to_string(),
                    plugin_id: "demo.plugin".to_string(),
                    title: id.to_string(),
                    trigger: trigger.map(|value| value.to_string()),
                    debounce_ms: 0,
                    max_results: 10,
                },
            }
        }
    }

    #[async_trait::async_trait]
    impl SearchProvider for StubProvider {
        fn descriptor(&self) -> &SearchProviderDescriptor {
            &self.descriptor
        }

        async fn search(&self, _context: &InputContext) -> Vec<SearchResult> {
            Vec::new()
        }
    }

    fn context(text: &str) -> InputContext {
        let generation = flick_domain::QueryGeneration::INITIAL;
        let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
        InputContext::from_snapshot(generation, &snapshot)
    }

    fn registry(providers: Vec<Arc<dyn SearchProvider>>) -> ProviderRegistry {
        let mut registry = ProviderRegistry::new();
        for provider in providers {
            registry.register(provider).expect("register");
        }
        registry
    }

    fn ids(providers: Vec<Arc<dyn SearchProvider>>) -> Vec<String> {
        providers
            .into_iter()
            .map(|provider| provider.descriptor().id.clone())
            .collect()
    }

    #[test]
    fn untriggered_provider_is_skipped() {
        let registry = registry(vec![Arc::new(StubProvider::new("apps", Some("apps")))]);
        assert!(registry.for_query(&context("echo")).is_empty());
    }

    #[test]
    fn triggered_provider_participates() {
        let registry = registry(vec![Arc::new(StubProvider::new("apps", Some("apps")))]);
        assert_eq!(ids(registry.for_query(&context("apps"))), vec!["apps"]);
        assert_eq!(
            ids(registry.for_query(&context("apps firefox"))),
            vec!["apps"]
        );
    }

    #[test]
    fn trigger_matches_chinese_pinyin_initials() {
        let registry = registry(vec![Arc::new(StubProvider::new("huohu", Some("火狐")))]);
        assert_eq!(ids(registry.for_query(&context("hh"))), vec!["huohu"]);
    }

    #[test]
    fn always_on_provider_always_participates() {
        let registry = registry(vec![Arc::new(StubProvider::new("all", None))]);
        assert_eq!(ids(registry.for_query(&context("anything"))), vec!["all"]);
        assert!(registry.for_query(&context("  ")).is_empty());
    }

    #[test]
    fn duplicate_provider_id_is_rejected() {
        let mut registry = ProviderRegistry::new();
        registry
            .register(Arc::new(StubProvider::new("apps", None)))
            .expect("first");
        let second = registry.register(Arc::new(StubProvider::new("apps", None)));
        assert!(second.is_err());
        assert_eq!(registry.descriptors().len(), 1);
    }

    #[test]
    fn unregister_plugin_removes_all_its_providers() {
        let mut registry = registry(vec![
            Arc::new(StubProvider::new("apps", None)),
            Arc::new(StubProvider::new("web", None)),
        ]);
        registry.unregister_plugin("demo.plugin");
        assert!(registry.descriptors().is_empty());
    }
}
