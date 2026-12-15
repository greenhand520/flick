//! SearchProvider 执行 —— 动态搜索来源的派发侧。
//!
//! 这里集中「派发命中的动态 Provider」的全部逻辑：按触发词过滤后的并发执行、
//! 每个 Provider 的硬超时、按用户启用开关过滤、结果截断与展示顺序。
//!
//! 与动作调用（[`crate::actions`]）、能力调用（[`crate::capabilities`]）、
//! Surface 打开（[`crate::surface`]）互不引用；由 [`crate::ActionRuntime`] 契合。

use crate::registry::ActionRegistry;
use flick_domain::settings::ConfigSnapshot;
use flick_domain::{InputContext, SearchProviderDescriptor};
use flick_plugin::SettingsProvider;
use flick_search::ProviderHandle;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 单个搜索 Provider 的执行上限（毫秒）。
///
/// 与 [`crate::actions::SEARCH_INVOKE_TIMEOUT_MS`] 同值：两者都在首屏路径上，
/// 叠加后最坏仍是 150ms 量级（Provider 之间并发）。超时的 Provider 本次查询
/// 静默缺席，不阻塞其它结果。
pub const SEARCH_PROVIDER_TIMEOUT_MS: u64 = 150;

/// 搜索 Provider 执行引擎：持有注册表与设置快照提供者的共享句柄。
pub(crate) struct SearchProviderRunner {
    /// 动作与能力注册表（含搜索 Provider 索引）。
    registry: Arc<RwLock<ActionRegistry>>,
    /// 设置快照提供者；`None` 表示设置系统不可用（按 descriptor 默认值）。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
}

impl SearchProviderRunner {
    /// 从共享状态创建执行引擎。
    pub(crate) fn new(
        registry: Arc<RwLock<ActionRegistry>>,
        settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    ) -> Self {
        Self { registry, settings }
    }

    /// 派发命中的动态 Provider（按触发词过滤，如网页搜索）。
    ///
    /// 插件本身不再是搜索结果：插件页 Surface 已删除，插件清单改由主页的
    /// 「我的插件」页展示，单个插件的贡献仍可经
    /// [`crate::ActionRuntime::plugins_snapshot`] 读到。
    pub(crate) async fn search_providers(
        &self,
        context: &InputContext,
    ) -> Vec<flick_domain::SearchResult> {
        // 空输入直接短路：任何 Provider 都不为空查询服务（入口行由动作搜索
        // 提供），这里不 wake 它们，避免白付一次 150ms 预算。
        if context.raw_text.trim().is_empty() {
            return Vec::new();
        }
        // 四个安全点：①并发（总耗时约等于最慢那个）；②每个任务 150ms 硬超时；
        // ③单任务 panic/超时只让自己缺席（`join_next` 的 `Err` 被跳过）；
        // ④结果按 `descriptor.max_results` 截断，数量不受插件控制。
        let mut providers = self.registry.read().await.providers_for_query(context);
        // 按用户启用开关过滤：禁用的 Provider 不 spawn、也不再读设置快照。
        let mut enabled: Vec<(ProviderHandle, ConfigSnapshot)> = Vec::new();
        for handle in providers.drain(..) {
            let settings = crate::settings::snapshot_for(&self.settings, &handle.owner);
            let desc = handle.provider.descriptor();
            if provider_enabled(&settings, desc) {
                enabled.push((handle, settings));
            }
        }
        let mut providers = enabled;
        // 展示顺序：聚合（Grid）在前、列表（List）在后；同模式按 Provider id 升序。
        providers.sort_by(|a, b| {
            let a = a.0.provider.descriptor();
            let b = b.0.provider.descriptor();
            let rank_a = u8::from(!matches!(
                a.result_view,
                flick_domain::SearchResultView::Grid
            ));
            let rank_b = u8::from(!matches!(
                b.result_view,
                flick_domain::SearchResultView::Grid
            ));
            rank_a.cmp(&rank_b).then_with(|| a.id.cmp(&b.id))
        });
        let mut rows: Vec<flick_domain::SearchResult> = Vec::new();
        if !providers.is_empty() {
            let mut set = tokio::task::JoinSet::new();
            for (order, (handle, settings)) in providers.into_iter().enumerate() {
                let context = context.clone();
                let descriptor = handle.provider.descriptor().clone();
                let limit = descriptor.max_results;
                let provider = handle.provider;
                let source = flick_domain::SearchSource {
                    provider_id: descriptor.id.clone(),
                    title: descriptor.title.clone(),
                    view: descriptor.result_view,
                };
                set.spawn(async move {
                    match tokio::time::timeout(
                        std::time::Duration::from_millis(SEARCH_PROVIDER_TIMEOUT_MS),
                        provider.search(&context, &settings),
                    )
                    .await
                    {
                        Ok(mut rows) => {
                            rows.truncate(limit);
                            for row in &mut rows {
                                row.source = Some(source.clone());
                            }
                            (order, rows)
                        }
                        Err(_) => {
                            tracing::warn!(
                                provider = %source.provider_id,
                                "provider search timed out"
                            );
                            (order, Vec::new())
                        }
                    }
                });
            }
            let mut collected: Vec<(usize, Vec<flick_domain::SearchResult>)> = Vec::new();
            while let Some(joined) = set.join_next().await {
                if let Ok(pair) = joined {
                    collected.push(pair);
                }
            }
            collected.sort_by_key(|(order, _)| *order);
            for (_, mut batch) in collected {
                rows.append(&mut batch);
            }
        }
        rows
    }
}

/// 该 provider 是否被用户启用：读 `provider_enabled_{id}`，缺省用 descriptor 默认值。
pub(crate) fn provider_enabled(
    settings: &ConfigSnapshot,
    desc: &SearchProviderDescriptor,
) -> bool {
    settings
        .bool(&crate::registry::provider_enabled_key(&desc.id))
        .unwrap_or(desc.enabled_by_default)
}
