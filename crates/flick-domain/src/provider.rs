//! 动态搜索来源契约。
//!
//! 放在 `flick-domain` 而不是 `flick-search`：`flick-plugin` 只依赖本 crate，
//! 若 trait 留在 `flick-search`，每个插件作者都会被追编译拼音引擎 `ib_pinyin`。

use async_trait::async_trait;
use std::sync::Arc;

use crate::descriptor::SearchProviderDescriptor;
use crate::input::InputContext;
use crate::search::SearchResult;

/// 动态搜索来源：由插件实现，返回自带调用目标的结果。
///
/// 与 `ActionHandler` 的分工：Action 由用户选中后调用一次，
/// Provider 由宿主在**每次查询**时调用，返回的每条结果自带 `InvocationTarget`。
///
/// 注意这里**没有**所属插件字段：归属由宿主在注册时从 `manifest.id` 记录，
/// 插件自述里不出现归属信息。
#[async_trait]
pub trait SearchProvider: Send + Sync {
    /// 该 Provider 的静态描述（id、触发词、结果上限等）。
    fn descriptor(&self) -> &SearchProviderDescriptor;

    /// 按当前输入上下文返回候选结果；实现方不应长时间阻塞。
    ///
    /// `settings` 是宿主在调用前取到的最新设置快照（所属插件命名空间）。
    /// 设置不在构造时读取：`search_providers()` 在插件注册阶段调用，
    /// 那时宿主还没接上设置服务，且契约要求该方法无副作用。
    async fn search(
        &self,
        context: &InputContext,
        settings: &flick_plugin::settings::ConfigSnapshot,
    ) -> Vec<SearchResult>;
}

/// 能提供动态搜索来源的插件。
///
/// [`flick_plugin::Plugin`] 只声明动作、能力与 UI 工厂——它住在契约层，不能
/// 反过来引用本模块的 [`SearchProvider`]（后者的签名带 `InputContext` 与
/// `SearchResult`，都是宿主内部模型）。宿主因此用这个扩展 trait 作为注册入口
/// 的追加约束：进程内插件按具体类型判断能否转成 `&dyn SearchProviderPlugin`，
/// 进程外插件天然不实现它。
pub trait SearchProviderPlugin {
    /// 该插件提供的动态搜索来源。
    ///
    /// 返回的实例会被宿主**长期持有**（注册后直到插件被注销），因此实现方必须
    /// 返回无副作用的稳定实例：不要在方法里做 I/O、读配置、扫描目录或启动后台任务。
    /// 真正的一次性初始化应放在 `PluginLifecycle::activate` 里——`register_plugin`
    /// 持有注册表写锁，慢初始化会拖住整个启动。
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use flick_plugin::id::QueryGeneration;
    use crate::input::{InputSource, SearchInputSnapshot};
    use crate::search::SearchResultView;

    /// 固定返回空结果的最小 Provider。
    struct StubProvider {
        descriptor: SearchProviderDescriptor,
    }

    impl StubProvider {
        fn new() -> Self {
            Self {
                descriptor: SearchProviderDescriptor {
                    id: "demo.provider".to_string(),
                    title: "Demo".to_string(),
                    enabled_by_default: true,
                    debounce_ms: 0,
                    max_results: 10,
                    result_view: SearchResultView::Grid,
                },
            }
        }
    }

    #[async_trait]
    impl SearchProvider for StubProvider {
        fn descriptor(&self) -> &SearchProviderDescriptor {
            &self.descriptor
        }

        async fn search(
            &self,
            _context: &InputContext,
            _settings: &flick_plugin::settings::ConfigSnapshot,
        ) -> Vec<SearchResult> {
            Vec::new()
        }
    }

    fn context(text: &str) -> InputContext {
        let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
        InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot)
    }

    /// trait 对象安全：可以作为 `Arc<dyn SearchProvider>` 持有。
    #[test]
    fn provider_is_object_safe() {
        let provider: Arc<dyn SearchProvider> = Arc::new(StubProvider::new());
        assert_eq!(provider.descriptor().id, "demo.provider");
    }

    /// `async_trait` 展开后的 `search` 可以被调用。
    #[test]
    fn search_can_be_awaited() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("build runtime");
        let rows = runtime.block_on(StubProvider::new().search(
            &context("hello"),
            &flick_plugin::settings::ConfigSnapshot::empty(),
        ));
        assert!(rows.is_empty());
    }
}
