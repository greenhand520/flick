//! SearchProvider 注册表：动态搜索来源（应用列表、网页搜索等）的登记处。
//!
//! trait 本身定义在 `flick-domain`（插件契约层只依赖它，不能被追拉入拼音引擎）；
//! 这里只保留宿主侧的运行时容器——登记「能力」（descriptor + 实现句柄），
//! 不缓存任何结果。何时调用、并发多少、超时多久由 `flick-runtime` /
//! `flick-application` 决定。

use std::collections::BTreeMap;
use std::sync::Arc;

use flick_domain::{InputContext, SearchProviderDescriptor};

pub use flick_domain::SearchProvider;

/// 一条 Provider 登记项。
#[derive(Clone)]
struct ProviderEntry {
    /// 归属插件 id：注册时由宿主从 `manifest.id` 记录，Provider 自述里不含此信息。
    owner: String,
    /// Provider 实现句柄。
    provider: Arc<dyn SearchProvider>,
}

/// 查询命中的 Provider 及其归属插件。
///
/// 归属随结果一起返回：调用方据此取**该插件**的设置快照再调用
/// `SearchProvider::search`，Provider 因此不需要在构造时读配置。
#[derive(Clone)]
pub struct ProviderHandle {
    /// 归属插件 id。
    pub owner: String,
    /// Provider 实现句柄。
    pub provider: Arc<dyn SearchProvider>,
}

/// Provider 注册表：Provider id → 登记项。
#[derive(Default, Clone)]
pub struct ProviderRegistry {
    entries: BTreeMap<String, ProviderEntry>,
}

impl ProviderRegistry {
    /// 创建一个空的注册表。
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// 注册一个 Provider；`owner` 是宿主从 `manifest.id` 取到的归属插件 id。
    ///
    /// id 重复时返回错误且不覆盖已注册项。
    pub fn register(
        &mut self,
        owner: &str,
        provider: Arc<dyn SearchProvider>,
    ) -> Result<(), String> {
        let id = provider.descriptor().id.clone();
        if self.entries.contains_key(&id) {
            return Err(format!("provider id already registered: {id}"));
        }
        self.entries.insert(
            id,
            ProviderEntry {
                owner: owner.to_string(),
                provider,
            },
        );
        Ok(())
    }

    /// 该 Provider id 是否已被占用（注册前预检用）。
    pub fn contains(&self, provider_id: &str) -> bool {
        self.entries.contains_key(provider_id)
    }

    /// 注销一个 Provider（插件卸载/禁用时调用）。
    pub fn unregister(&mut self, provider_id: &str) -> Option<Arc<dyn SearchProvider>> {
        self.entries.remove(provider_id).map(|entry| entry.provider)
    }

    /// 列出全部 Provider 描述与归属插件 id（按 Provider id 升序）。
    ///
    /// 第一元是 owner：catalog 用它把 Provider 分派到对应插件的贡献列表。
    pub fn descriptors(&self) -> Vec<(&str, &SearchProviderDescriptor)> {
        self.entries
            .values()
            .map(|entry| (entry.owner.as_str(), entry.provider.descriptor()))
            .collect()
    }

    /// 按归属插件 id 批量注销（插件依赖失效/卸载时调用）。
    pub fn unregister_plugin(&mut self, owner: &str) {
        self.entries.retain(|_, entry| entry.owner != owner);
    }

    /// 返回本次查询应参与的 Provider（按 id 升序，保证确定性）。
    ///
    /// - `trigger: Some(t)`：只有当查询的第一个词命中 `t`（字面或拼音/首字母）时参与；
    /// - `trigger: None`：始终参与。
    ///
    /// 空查询只返回 `participates_when_empty` 置位的 Provider——常驻入口
    /// （如搜索引擎列表）需要在没有输入时也出现。
    pub fn for_query(&self, context: &InputContext) -> Vec<ProviderHandle> {
        let query = context.raw_text.trim();
        let empty = query.is_empty();
        self.entries
            .values()
            .filter(|entry| {
                let descriptor = entry.provider.descriptor();
                if empty && !descriptor.participates_when_empty {
                    return false;
                }
                match descriptor.trigger.as_deref() {
                    // 空查询没有「第一个词」，触发词天然不命中。
                    Some(trigger) => !empty && crate::score::trigger_matches(trigger, query),
                    None => true,
                }
            })
            .map(|entry| ProviderHandle {
                owner: entry.owner.clone(),
                provider: Arc::clone(&entry.provider),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{InputSource, SearchInputSnapshot, SearchResult, SearchResultView};

    /// 固定返回空结果、可指定 trigger 的最小 Provider。
    struct StubProvider {
        descriptor: SearchProviderDescriptor,
    }

    impl StubProvider {
        fn new(id: &str, trigger: Option<&str>) -> Self {
            Self {
                descriptor: SearchProviderDescriptor {
                    id: id.to_string(),
                    title: id.to_string(),
                    trigger: trigger.map(|value| value.to_string()),
                    debounce_ms: 0,
                    max_results: 10,
                    result_view: SearchResultView::Grid,
                    participates_when_empty: false,
                },
            }
        }
        /// 标记为空查询也参与（常驻入口）。
        fn participating_when_empty(mut self) -> Self {
            self.descriptor.participates_when_empty = true;
            self
        }
    }

    #[async_trait::async_trait]
    impl SearchProvider for StubProvider {
        fn descriptor(&self) -> &SearchProviderDescriptor {
            &self.descriptor
        }

        async fn search(
            &self,
            _context: &InputContext,
            _settings: &flick_domain::ConfigSnapshot,
        ) -> Vec<SearchResult> {
            Vec::new()
        }
    }

    fn context(text: &str) -> InputContext {
        let generation = flick_domain::QueryGeneration::INITIAL;
        let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
        InputContext::from_snapshot(generation, &snapshot)
    }

    /// 把一组 Provider 全部挂在 `owner` 名下。
    fn registry(owner: &str, providers: Vec<Arc<dyn SearchProvider>>) -> ProviderRegistry {
        let mut registry = ProviderRegistry::new();
        for provider in providers {
            registry.register(owner, provider).expect("register");
        }
        registry
    }

    fn ids(providers: Vec<ProviderHandle>) -> Vec<String> {
        providers
            .into_iter()
            .map(|handle| handle.provider.descriptor().id.clone())
            .collect()
    }

    #[test]
    fn untriggered_provider_is_skipped() {
        let registry = registry(
            "demo.plugin",
            vec![Arc::new(StubProvider::new("apps", Some("apps")))],
        );
        assert!(registry.for_query(&context("echo")).is_empty());
    }

    #[test]
    fn triggered_provider_participates() {
        let registry = registry(
            "demo.plugin",
            vec![Arc::new(StubProvider::new("apps", Some("apps")))],
        );
        assert_eq!(ids(registry.for_query(&context("apps"))), vec!["apps"]);
        assert_eq!(
            ids(registry.for_query(&context("apps firefox"))),
            vec!["apps"]
        );
    }

    #[test]
    fn trigger_matches_chinese_pinyin_initials() {
        let registry = registry(
            "demo.plugin",
            vec![Arc::new(StubProvider::new("huohu", Some("火狐")))],
        );
        assert_eq!(ids(registry.for_query(&context("hh"))), vec!["huohu"]);
    }

    #[test]
    fn always_on_provider_always_participates() {
        let registry = registry("demo.plugin", vec![Arc::new(StubProvider::new("all", None))]);
        assert_eq!(ids(registry.for_query(&context("anything"))), vec!["all"]);
        assert!(registry.for_query(&context("  ")).is_empty());
    }

    /// 常驻入口：空查询下只有声明了 `participates_when_empty` 的 Provider 出现。
    #[test]
    fn empty_query_only_returns_resident_providers() {
        let registry = registry(
            "demo.plugin",
            vec![
                Arc::new(StubProvider::new("resident", None).participating_when_empty()),
                Arc::new(StubProvider::new("lazy", None)),
            ],
        );
        assert_eq!(ids(registry.for_query(&context(""))), vec!["resident"]);
        assert_eq!(
            ids(registry.for_query(&context("x"))),
            vec!["lazy", "resident"]
        );
    }

    #[test]
    fn duplicate_provider_id_is_rejected() {
        let mut registry = ProviderRegistry::new();
        registry
            .register("demo.plugin", Arc::new(StubProvider::new("apps", None)))
            .expect("first");
        let second = registry.register("other.plugin", Arc::new(StubProvider::new("apps", None)));
        assert!(second.is_err());
        assert_eq!(registry.descriptors().len(), 1);
        assert!(registry.contains("apps"));
        assert!(!registry.contains("missing"));
    }

    /// 归属由宿主记账：注销 A 只删 A 名下的 Provider，B 不受影响。
    #[test]
    fn unregister_plugin_removes_only_that_owner() {
        let mut registry = ProviderRegistry::new();
        registry
            .register("demo.plugin", Arc::new(StubProvider::new("apps", None)))
            .expect("a");
        registry
            .register("other.plugin", Arc::new(StubProvider::new("web", None)))
            .expect("b");
        registry.unregister_plugin("demo.plugin");
        assert_eq!(registry.descriptors().len(), 1);
        assert_eq!(registry.descriptors()[0].0, "other.plugin");
        assert_eq!(registry.descriptors()[0].1.id, "web");
    }

    /// `descriptors` 把 owner 与描述一起返回，供 catalog 分派。
    #[test]
    fn descriptors_report_owner() {
        let registry = registry(
            "demo.plugin",
            vec![Arc::new(StubProvider::new("apps", None))],
        );
        let descriptors = registry.descriptors();
        assert_eq!(descriptors.len(), 1);
        assert_eq!(descriptors[0].0, "demo.plugin");
        assert_eq!(descriptors[0].1.id, "apps");
    }
}
