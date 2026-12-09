//! 搜索来源：把引擎与网站变成可搜索的结果行。
//!
//! Provider 无触发词（`trigger: None`）：任何非空输入都会问它，出行与否由
//! 自己的过滤决定（可用 `engines_pinned` 让引擎始终常驻）。空输入由 runtime
//! 统一短路，任何 Provider 都不会被调用。
//!
//! 每一行自带 `InvocationTarget::Action { input }`，`input.fields` 里放
//! `engine` / `site` 的 id。引擎行的 `text` 是**真正要搜的词**：
//!
//! - 查询的第一个词命中该引擎的关键词（名称 / id / 别名，含拼音与首字母）时，
//!   这一行是「选这个引擎」的入口，`text` 只留关键词之后的内容（`goo` → 空、
//!   `goo rust` → `rust`）。为空时动作回 `NeedsInput`，面板进入补参模式并显示
//!   引擎名；非空则直接搜剩余内容。
//! - 未命中关键词（如 `rust`，引擎只是常驻列出）时 `text` 保留整条输入，
//!   动作直接打开浏览器搜它。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionId, ActionInput, ConfigSnapshot, Entry, EntryDisplay, EntryInvocation, InputContext,
    SearchProvider, SearchProviderDescriptor, SearchResult, SearchResultView,
};
use flick_search::Searcher;

use super::action::{ENGINE_FIELD, SITE_FIELD, WEB_SEARCH_ACTION_ID, WEB_SEARCH_SITE_ACTION_ID};
use super::config::{self, Engine, Site};

/// 引擎来源 id。
pub const ENGINE_PROVIDER_ID: &str = "flick.builtin.web_favorite.engines";
/// 网站来源 id。
pub const SITE_PROVIDER_ID: &str = "flick.builtin.web_favorite.sites";

/// 引擎行的基础分数：排在网站行与普通动作结果之前。
const ENGINE_SCORE: f64 = 0.95;
/// 网站行的基础分数。
const SITE_SCORE: f64 = 0.8;

/// 引擎来源。
pub struct EnginesProvider {
    descriptor: SearchProviderDescriptor,
    searcher: Searcher,
}

impl EnginesProvider {
    /// 构造引擎来源。
    pub fn new() -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: ENGINE_PROVIDER_ID.into(),
                title: "搜索引擎".into(),
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: 20,
                result_view: SearchResultView::Grid,
            },
            searcher: Searcher::shared(),
        }
    }
}

impl Default for EnginesProvider {
    fn default() -> Self {
        Self::new()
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
            .filter(|engine| pinned || keyword_hit(&self.searcher, engine, query))
            .map(|engine| engine_row(&self.searcher, &engine, query))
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
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: 20,
                result_view: SearchResultView::Grid,
            },
        }
    }
}

impl Default for SitesProvider {
    fn default() -> Self {
        Self::new()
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
            .filter(|site| title_matches(&site.title, query))
            .map(|site| site_row(&site, query))
            .collect()
    }
}/// 引擎行：`fields.engine` 决定搜哪个引擎，`text` 是真正要搜的词。
///
/// 关键词命中（`goo`/`谷歌`/`google` 等首词命中引擎名，含拼音）与「真搜索词」
/// 要分开处理，否则点命中行会直接把关键词当搜索词开浏览器：
///
/// - 命中关键词：这一行是「选这个引擎」的入口，`text` 剥掉关键词本身，
///   只剩后面的搜索内容（如 `goo rust` → `rust`，`goo` → 空）。动作用空/剩余
///   文本调 [`super::action::plan_search`]，空则回 `NeedsInput` 进入搜索模式。
/// - 未命中关键词（如 `rust`，引擎只是常驻列出）：`text` 保留整条输入，
///   动作直接打开浏览器搜它。
fn engine_row(searcher: &Searcher, engine: &Engine, query: &str) -> SearchResult {
    let mut fields = BTreeMap::new();
    fields.insert(ENGINE_FIELD.to_string(), engine.id.clone());
    let search_text = strip_keyword(searcher, engine, query);
    let hit = keyword_hit(searcher, engine, query);
    let subtitle = if query.is_empty() {
        "搜索引擎".to_string()
    } else if search_text.is_empty() && hit {
        format!("在 {} 搜索", engine.title)
    } else {
        format!("在 {} 搜索「{search_text}」", engine.title)
    };
    let icon = engine.icon();
    let icon_string = match &icon {
        flick_domain::IconRef::Svg(svg) => svg.clone(),
        flick_domain::IconRef::Path(path) => path.clone(),
    };
    SearchResult {
        id: format!("web:engine:{}", engine.id),
        title: engine.title.clone(),
        subtitle: Some(subtitle.clone()),
        icon: Some(icon),
        score: ENGINE_SCORE,
        // 结果行自带绑定输入：`fields.engine` + 真搜索词 `text`。点它即一次父动作
        // 调用（统一模型），句柄即该输入本身，供「最近使用」重执行自解释。
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(WEB_SEARCH_ACTION_ID),
            item_id: format!("engine:{}", engine.id),
            input: ActionInput::plain_text(search_text.clone()).with_fields(fields.clone()),
            display: Some(EntryDisplay {
                title: engine.title.clone(),
                subtitle: Some(subtitle.clone()),
                icon: Some(flick_domain::IconRef::Path(icon_string)),
                badge: None,
                plugin_id: Some("flick.builtin.web_favorite".into()),
                plugin_name: Some("网页搜索".into()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: None,
        group_kind: if hit {
            flick_domain::ResultGroupKind::Keyword
        } else {
            flick_domain::ResultGroupKind::InputType
        },
    }
}

/// 查询的第一个词是否命中该引擎的关键词（字面或拼音/首字母）。
///
/// 复用 `flick_search::trigger_matches`：只比较第一个词，且支持中文触发词的
/// 拼音全拼与首字母缩写（如「谷歌」可被 `gu`/`guge`/`gg` 命中）。
fn keyword_hit(searcher: &Searcher, engine: &Engine, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return false;
    }
    engine_keywords(engine)
        .iter()
        .any(|keyword| searcher.trigger_matches(keyword, query))
}

/// 剥掉查询里的「关键词」部分，返回真正要搜的词。
///
/// 命中关键词时只保留关键词之后的内容（去掉中间空白）；未命中时原样返回
/// 整条查询（作为真搜索词）。
fn strip_keyword(searcher: &Searcher, engine: &Engine, query: &str) -> String {
    let query = query.trim();
    if !keyword_hit(searcher, engine, query) {
        return query.to_string();
    }
    let (_, rest) = match query.split_once(char::is_whitespace) {
        Some((first, rest)) => (first, rest),
        None => (query, ""),
    };
    rest.trim().to_string()
}

/// 一个引擎的关键词集合：受管关键词（1–3 个）+ 展示名 + 稳定 id。
///
/// 受管关键词来自 `Engine.keywords`（内置项有默认值，自定义引擎可配置）；
/// 名称与 id 补在后面，保证 `google`/`Google` 等仍能触发。
fn engine_keywords(engine: &Engine) -> Vec<String> {
    let mut out: Vec<String> = engine.keywords.clone();
    for extra in [&engine.title, &engine.id] {
        if !out.iter().any(|k| k == extra) {
            out.push(extra.clone());
        }
    }
    out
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
        subtitle: Some(subtitle.clone()),
        icon: None,
        score: SITE_SCORE,
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(WEB_SEARCH_SITE_ACTION_ID),
            item_id: format!("site:{}", site.id),
            input: ActionInput::plain_text(query).with_fields(fields.clone()),
            display: Some(EntryDisplay {
                title: site.title.clone(),
                subtitle: Some(subtitle),
                icon: None,
                badge: None,
                plugin_id: Some("flick.builtin.web_favorite".into()),
                plugin_name: Some("网页搜索".into()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: None,
        group_kind: flick_domain::ResultGroupKind::InputType,
    }
}

/// 名称是否包含查询词（大小写无关，用于网站行的名称收窄）。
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
    use crate::web_favorite::config::{ENGINES_PINNED_KEY, builtin_engines, builtin_sites};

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
    fn engine_rows_are_pinned_by_default() {
        let engines =
            block_on(EnginesProvider::new().search(&context("rust"), &ConfigSnapshot::empty()));
        assert_eq!(engines.len(), 5);
        assert_eq!(engines[0].title, "Google");
    }

    #[test]
    fn engine_row_carries_engine_field_and_current_text() {
        let row = engine_row(&Searcher::shared(), &builtin_engines()[0], "rust");
        let Entry::Invocation(inv) = &row.entry else {
            panic!("结果行必须自带 Action 条目");
        };
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_ACTION_ID);
        assert_eq!(inv.item_id, "engine:google");
        assert_eq!(inv.input.field(ENGINE_FIELD), Some("google"));
        assert_eq!(inv.input.text, "rust");
    }

    #[test]
    fn site_row_carries_site_field() {
        let bilibili = builtin_sites()
            .into_iter()
            .find(|site| site.id == "bilibili")
            .expect("bilibili 为内置站点");
        let row = site_row(&bilibili, "");
        let Entry::Invocation(inv) = &row.entry else {
            panic!("结果行必须自带 Action 条目");
        };
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_SITE_ACTION_ID);
        assert_eq!(inv.item_id, "site:bilibili");
        assert_eq!(inv.input.field(SITE_FIELD), Some("bilibili"));
    }

    #[test]
    fn query_narrows_sites_by_title() {
        let sites =
            block_on(SitesProvider::new().search(&context("知乎"), &ConfigSnapshot::empty()));
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].title, "知乎");
    }

    #[test]
    fn engines_stay_pinned_by_default_and_can_be_unpinned() {
        let pinned =
            block_on(EnginesProvider::new().search(&context("rust"), &ConfigSnapshot::empty()));
        assert_eq!(pinned.len(), 5, "默认始终列出全部引擎");

        let unpinned = settings(&[(ENGINES_PINNED_KEY, SettingValue::Bool(false))]);
        let filtered = block_on(EnginesProvider::new().search(&context("rust"), &unpinned));
        assert!(filtered.is_empty(), "关闭常驻后无关查询不再出引擎行");

        let by_name = block_on(EnginesProvider::new().search(&context("goo"), &unpinned));
        assert_eq!(by_name.len(), 1, "按名称仍能搜到");
        assert_eq!(by_name[0].title, "Google");
    }

    #[test]
    fn engine_row_binds_engine_and_query_in_input() {
        let row = engine_row(&Searcher::shared(), &builtin_engines()[0], "goo rust");
        let Entry::Invocation(inv) = &row.entry else {
            panic!("引擎行应带 Action 条目");
        };
        assert_eq!(inv.item_id, "engine:google");
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_ACTION_ID);
        assert_eq!(inv.input.field(ENGINE_FIELD), Some("google"));
        assert_eq!(inv.input.text, "rust");
    }

    #[test]
    fn site_row_exposes_execution_item() {
        let bilibili = builtin_sites()
            .into_iter()
            .find(|site| site.id == "bilibili")
            .expect("bilibili 为内置站点");
        let row = site_row(&bilibili, "rust");
        let Entry::Invocation(inv) = &row.entry else {
            panic!("网站行应带 Action 条目");
        };
        assert_eq!(inv.item_id, "site:bilibili");
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_SITE_ACTION_ID);
        assert_eq!(inv.input.field(SITE_FIELD), Some("bilibili"));
        assert_eq!(inv.input.text, "rust");
    }
}

#[cfg(test)]
mod keyword_tests {
    use super::*;
    use crate::web_favorite::config::builtin_engines;

    fn google() -> Engine {
        builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置")
    }

    #[test]
    fn keyword_hit_matches_alias_name_and_pinyin() {
        let g = google();
        // 字面别名 / id / 展示名
        assert!(keyword_hit(&Searcher::shared(), &g, "goo"));
        assert!(keyword_hit(&Searcher::shared(), &g, "谷歌"));
        assert!(keyword_hit(&Searcher::shared(), &g, "google"));
        // 拼音全拼 / 首字母
        assert!(keyword_hit(&Searcher::shared(), &g, "gu"));
        assert!(keyword_hit(&Searcher::shared(), &g, "guge"));
        assert!(keyword_hit(&Searcher::shared(), &g, "gg"));
        // 真搜索词不命中
        assert!(!keyword_hit(&Searcher::shared(), &g, "rust"));
    }

    #[test]
    fn keyword_only_strips_to_empty_so_action_asks() {
        let g = google();
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "goo"), "");
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "谷歌"), "");
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "google"), "");
    }

    #[test]
    fn keyword_plus_term_strips_to_remaining_term() {
        let g = google();
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "goo rust"), "rust");
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "谷歌 rust 语言"), "rust 语言");
    }

    #[test]
    fn non_keyword_keeps_whole_query_as_search_term() {
        let g = google();
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "rust"), "rust");
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "rust 语言"), "rust 语言");
    }
}
