//! 常驻搜索来源：把引擎与网站变成可搜索的结果行。
//!
//! Provider 无触发词（`trigger: None`）且 `participates_when_empty` 置位：面板
//! 一打开（空输入）就列出全部引擎与网站，输入文字后按名称收窄（可用
//! `engines_pinned` 让引擎始终常驻）。
//!
//! 每一行自带 `InvocationTarget::Action { input }`，`input.fields` 里放
//! `engine` / `site` 的 id；`text` 放当前查询——用户点引擎时既有文字就是
//! 搜索词，没有文字则动作回 `NeedsInput`，面板进入补参模式并显示引擎名。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionId, ActionInput, ConfigSnapshot, InputContext, InvocationTarget, SearchProvider,
    SearchProviderDescriptor, SearchResult, SearchResultView,
};

use super::action::{ENGINE_FIELD, SITE_FIELD, WEB_SEARCH_ACTION_ID, WEB_SEARCH_SITE_ACTION_ID};
use super::config::{self, Engine, Site};

/// 引擎来源 id。
pub const ENGINE_PROVIDER_ID: &str = "flick.builtin.web_search.engines";
/// 网站来源 id。
pub const SITE_PROVIDER_ID: &str = "flick.builtin.web_search.sites";

/// 引擎行的基础分数：排在网站行与普通动作结果之前。
const ENGINE_SCORE: f64 = 0.95;
/// 网站行的基础分数。
const SITE_SCORE: f64 = 0.8;

/// 引擎来源。
pub struct EnginesProvider {
    descriptor: SearchProviderDescriptor,
}

impl EnginesProvider {
    /// 构造引擎来源。
    pub fn new() -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: ENGINE_PROVIDER_ID.into(),
                title: "搜索引擎".into(),
                trigger: None,
                debounce_ms: 0,
                max_results: 20,
                result_view: SearchResultView::Grid,
                participates_when_empty: true,
            },
        }
    }
}

#[async_trait]
impl SearchProvider for EnginesProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(&self, context: &InputContext, settings: &ConfigSnapshot) -> Vec<SearchResult> {
        let query = context.raw_text.trim();
        let pinned = config::engines_pinned(settings);
        config::engines(settings)
            .into_iter()
            .filter(|engine| pinned || query.is_empty() || engine_matches(engine, query))
            .map(|engine| engine_row(&engine, query))
            .collect()
    }
}

/// 网站来源。
pub struct SitesProvider {
    descriptor: SearchProviderDescriptor,
}

impl SitesProvider {
    /// 构造网站来源。
    pub fn new() -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: SITE_PROVIDER_ID.into(),
                title: "网站".into(),
                trigger: None,
                debounce_ms: 0,
                max_results: 20,
                result_view: SearchResultView::Grid,
                participates_when_empty: true,
            },
        }
    }
}

#[async_trait]
impl SearchProvider for SitesProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(&self, context: &InputContext, settings: &ConfigSnapshot) -> Vec<SearchResult> {
        let query = context.raw_text.trim();
        config::sites(settings)
            .into_iter()
            .filter(|site| query.is_empty() || title_matches(&site.title, query))
            .map(|site| site_row(&site, query))
            .collect()
    }
}

/// 引擎行：`fields.engine` 决定搜哪个引擎，`text` 是当前查询。
fn engine_row(engine: &Engine, query: &str) -> SearchResult {
    let mut fields = BTreeMap::new();
    fields.insert(ENGINE_FIELD.to_string(), engine.id.clone());
    let subtitle = if query.is_empty() {
        "搜索引擎".to_string()
    } else {
        format!("在 {} 搜索「{query}」", engine.title)
    };
    SearchResult {
        id: format!("web:engine:{}", engine.id),
        title: engine.title.clone(),
        subtitle: Some(subtitle),
        icon: Some(engine.icon()),
        score: ENGINE_SCORE,
        target: InvocationTarget::action_with_input(
            ActionId::from_static(WEB_SEARCH_ACTION_ID),
            ActionInput::plain_text(query).with_fields(fields),
        ),
        group: None,
        highlight: None,
        execution: None,
        facet: None,
        source: None,
    }
}

/// 网站行：`fields.site` 决定打开哪个站；`text` 非空且站点支持站内搜索时
/// 直接带上查询词。
fn site_row(site: &Site, query: &str) -> SearchResult {
    let mut fields = BTreeMap::new();
    fields.insert(SITE_FIELD.to_string(), site.id.clone());
    let subtitle = match (&site.search, query.is_empty()) {
        (Some(_), false) => format!("在 {} 搜索「{query}」", site.title),
        _ => site.home.clone(),
    };
    SearchResult {
        id: format!("web:site:{}", site.id),
        title: site.title.clone(),
        subtitle: Some(subtitle),
        icon: None,
        score: SITE_SCORE,
        target: InvocationTarget::action_with_input(
            ActionId::from_static(WEB_SEARCH_SITE_ACTION_ID),
            ActionInput::plain_text(query).with_fields(fields),
        ),
        group: None,
        highlight: None,
        execution: None,
        facet: None,
        source: None,
    }
}

/// 引擎是否被查询词命中：名称与别名的大小写无关前缀/子串匹配。
///
/// 别名只覆盖内置项；自定义引擎靠名称本身。
fn engine_matches(engine: &Engine, query: &str) -> bool {
    let query = query.to_lowercase();
    let aliases: &[&str] = match engine.id.as_str() {
        "google" => &["谷歌", "goo"],
        "bing" => &["必应"],
        "duckduckgo" => &["duck", "ddg"],
        "github" => &["gh"],
        "zhihu" => &["知乎", "zh"],
        _ => &[],
    };
    title_matches(&engine.title, &query)
        || query.starts_with(&engine.id)
        || aliases
            .iter()
            .any(|alias| alias.starts_with(&query) || query.starts_with(alias))
}

/// 名称是否包含查询词（大小写无关）。
fn title_matches(title: &str, query: &str) -> bool {
    !query.is_empty() && title.to_lowercase().contains(query)
}

/// 插件把两个来源交给宿主。
pub fn providers() -> Vec<Arc<dyn SearchProvider>> {
    vec![
        Arc::new(EnginesProvider::new()),
        Arc::new(SitesProvider::new()),
    ]
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc as StdArc;
    use std::task::{Context as TaskContext, Poll, Wake, Waker};

    use flick_domain::{InputSource, QueryGeneration, SearchInputSnapshot, SettingValue};

    use super::*;
    use crate::web_search::config::{builtin_engines, builtin_sites, ENGINES_PINNED_KEY};

    fn context(text: &str) -> InputContext {
        let snapshot = SearchInputSnapshot::text(text, InputSource::Manual);
        InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot)
    }

    /// 极简阻塞执行器：这些 future 立即就绪，测试内不必引入运行时。
    fn block_on<F: Future>(future: F) -> F::Output {
        struct NoopWaker;
        impl Wake for NoopWaker {
            fn wake(self: StdArc<Self>) {}
        }
        let waker = Waker::from(StdArc::new(NoopWaker));
        let mut cx = TaskContext::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    fn settings(values: &[(&str, SettingValue)]) -> ConfigSnapshot {
        let mut snapshot = ConfigSnapshot::empty();
        snapshot.namespace = "flick.builtin.web_search".to_string();
        for (key, value) in values {
            snapshot.values.insert((*key).to_string(), value.clone());
        }
        snapshot
    }

    #[test]
    fn empty_query_lists_every_engine_and_site() {
        let settings = ConfigSnapshot::empty();
        let engines = block_on(EnginesProvider::new().search(&context(""), &settings));
        assert_eq!(engines.len(), 5);
        assert_eq!(engines[0].title, "Google");
        let sites = block_on(SitesProvider::new().search(&context(""), &settings));
        assert_eq!(sites.len(), 5);
        assert!(sites.iter().any(|row| row.title == "bilibili"));
    }

    #[test]
    fn engine_row_carries_engine_field_and_current_text() {
        let row = engine_row(&builtin_engines()[0], "rust");
        let InvocationTarget::Action { action_id, input } = &row.target else {
            panic!("结果行必须自带 Action 目标");
        };
        assert_eq!(action_id.as_str(), WEB_SEARCH_ACTION_ID);
        assert_eq!(input.field(ENGINE_FIELD), Some("google"));
        assert_eq!(input.text, "rust");
    }

    #[test]
    fn site_row_carries_site_field() {
        let bilibili = builtin_sites()
            .into_iter()
            .find(|site| site.id == "bilibili")
            .expect("bilibili 为内置站点");
        let row = site_row(&bilibili, "");
        let InvocationTarget::Action { action_id, input } = &row.target else {
            panic!("结果行必须自带 Action 目标");
        };
        assert_eq!(action_id.as_str(), WEB_SEARCH_SITE_ACTION_ID);
        assert_eq!(input.field(SITE_FIELD), Some("bilibili"));
    }

    #[test]
    fn query_narrows_sites_by_title() {
        let sites = block_on(SitesProvider::new().search(&context("知乎"), &ConfigSnapshot::empty()));
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].title, "知乎");
    }

    #[test]
    fn engines_stay_pinned_by_default_and_can_be_unpinned() {
        let pinned = block_on(EnginesProvider::new().search(
            &context("rust"),
            &ConfigSnapshot::empty(),
        ));
        assert_eq!(pinned.len(), 5, "默认始终列出全部引擎");

        let unpinned = settings(&[(ENGINES_PINNED_KEY, SettingValue::Bool(false))]);
        let filtered = block_on(EnginesProvider::new().search(&context("rust"), &unpinned));
        assert!(filtered.is_empty(), "关闭常驻后无关查询不再出引擎行");

        let by_name = block_on(EnginesProvider::new().search(&context("goo"), &unpinned));
        assert_eq!(by_name.len(), 1, "按名称仍能搜到");
        assert_eq!(by_name[0].title, "Google");
    }
}
