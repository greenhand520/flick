//! 搜索来源：把引擎、网站与分类变成可搜索的结果行。
//!
//! Provider 无触发词（`trigger: None`）：任何非空输入都会问它，出行与否由
//! 自己的过滤决定。数据来自插件自管的 [`Store`](super::store::Store)（经
//! [`StoreSlot`](super::store::StoreSlot) 共享）。
//!
//! 每一行自带 `InvocationTarget::Action { input }`，`input.fields` 里放
//! `engine` / `site` 的 id。引擎行的 `text` 是**真正要搜的词**：
//!
//! - 查询的第一个词命中该引擎的关键词（名称 / id / 别名，含拼音与首字母）
//!   时，这一行是「选这个引擎」的入口，`text` 只留关键词之后的内容
//!   （`goo` → 空、`goo rust` → `rust`）。为空时动作回 `NeedsInput`，面板
//!   进入补参模式并显示引擎名；非空则直接搜剩余内容。
//! - 未命中关键词（如 `rust`，引擎只是常驻列出）时 `text` 保留整条输入，
//!   动作直接打开浏览器搜它。
//!
//! 排序：常驻引擎（无条件出行，排最前）→ 关键词命中的引擎 → 分类 → 站点。
//!
//! 分类行：输入命中分类名（字面或拼音首字母，如「开发」`kf`/`kaifa`）时，
//! 返回一行「打开 <分类>」，点击经「打开分类」动作在浏览器打开该分类下的
//! 全部网站首页。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionId, ActionInput, ConfigSnapshot, Entry, EntryDisplay, EntryInvocation, InputContext,
    ResultGroupKind, SearchProvider, SearchProviderDescriptor, SearchResult, SearchResultView,
};
use flick_search::Searcher;

use super::action::{
    CATEGORY_FIELD, ENGINE_FIELD, SITE_FIELD, WEB_SEARCH_ACTION_ID, WEB_SEARCH_CATEGORY_ACTION_ID,
    WEB_SEARCH_SITE_ACTION_ID,
};
use super::model::{Category, Engine, Site};
use super::store::StoreSlot;

/// 引擎来源 id。
pub const ENGINE_PROVIDER_ID: &str = "flick.builtin.web_favorite.engines";
/// 网站来源 id。
pub const SITE_PROVIDER_ID: &str = "flick.builtin.web_favorite.sites";

/// 引擎行的基础分数：排在网站行与普通动作结果之前。
const ENGINE_SCORE: f64 = 0.95;
/// 分类行的基础分数。
const CATEGORY_SCORE: f64 = 0.85;
/// 网站行的基础分数。
const SITE_SCORE: f64 = 0.8;

/// 引擎来源。
pub struct EnginesProvider {
    descriptor: SearchProviderDescriptor,
    searcher: Searcher,
    store: Arc<StoreSlot>,
}

impl EnginesProvider {
    /// 构造引擎来源。
    pub fn new(store: Arc<StoreSlot>) -> Self {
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
            store,
        }
    }
}

#[async_trait]
impl SearchProvider for EnginesProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(
        &self,
        context: &InputContext,
        _settings: &ConfigSnapshot,
    ) -> Vec<SearchResult> {
        let query = context.raw_text.trim();
        let icons_dir = self.store.icons_dir();
        let searcher = &self.searcher;
        self.store.get().with(|data| {
            data.engines
                .iter()
                .filter(|engine| engine.resident || keyword_hit(searcher, engine, query))
                .map(|engine| engine_row(searcher, engine, query, icons_dir.as_deref()))
                .collect()
        })
    }
}

/// 网站来源：网站行 + 分类行。
pub struct SitesProvider {
    descriptor: SearchProviderDescriptor,
    searcher: Searcher,
    store: Arc<StoreSlot>,
}

impl SitesProvider {
    /// 构造网站来源。
    pub fn new(store: Arc<StoreSlot>) -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: SITE_PROVIDER_ID.into(),
                title: "网站".into(),
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: 20,
                result_view: SearchResultView::Grid,
            },
            searcher: Searcher::shared(),
            store,
        }
    }
}

#[async_trait]
impl SearchProvider for SitesProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(
        &self,
        context: &InputContext,
        _settings: &ConfigSnapshot,
    ) -> Vec<SearchResult> {
        let query = context.raw_text.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let icons_dir = self.store.icons_dir();
        let searcher = &self.searcher;
        self.store.get().with(|data| {
            // 分类行：名称（字面或拼音）命中时给「打开该分类全部网站」的入口。
            // 默认分类是兜底容器（用户没法给它归属站点），不作为结果返回。
            let mut rows: Vec<SearchResult> = data
                .categories
                .iter()
                .filter(|category| category.id != super::model::DEFAULT_CATEGORY_ID)
                .filter(|category| title_matches(searcher, &category.title, query))
                .map(|category| category_row(data, category, icons_dir.as_deref()))
                .collect();
            // 站点行：标题（字面或拼音）命中即出行。
            rows.extend(
                data.sites
                    .iter()
                    .filter(|site| title_matches(searcher, &site.title, query))
                    .map(|site| site_row(site, query, icons_dir.as_deref())),
            );
            rows
        })
    }
}

/// 引擎行：`fields.engine` 决定搜哪个引擎，`text` 是真正要搜的词。
///
/// 关键词命中（`goo`/`谷歌`/`google` 等首词命中引擎名，含拼音）与「真搜索词」
/// 要分开处理，否则点命中行会直接把关键词当搜索词开浏览器：
///
/// - 命中关键词：这一行是「选这个引擎」的入口，`text` 剥掉关键词本身，
///   只剩后面的搜索内容（如 `goo rust` → `rust`，`goo` → 空）。动作用空/剩余
///   文本调 [`super::action::plan_search`]，空则回 `NeedsInput` 进入搜索模式。
/// - 未命中关键词（如 `rust`，引擎只是常驻列出）：`text` 保留整条输入，
///   动作直接打开浏览器搜它。
fn engine_row(
    searcher: &Searcher,
    engine: &Engine,
    query: &str,
    icons_dir: Option<&std::path::Path>,
) -> SearchResult {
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
    let icon = super::config::engine_icon(engine, icons_dir);
    SearchResult {
        id: format!("web:engine:{}", engine.id),
        title: engine.title.clone(),
        subtitle: Some(subtitle.clone()),
        icon: Some(icon.clone()),
        score: ENGINE_SCORE,
        // 结果行自带绑定输入：`fields.engine` + 真搜索词 `text`。点它即一次父动作
        // 调用（统一模型），句柄即该输入本身，供「最近使用」重执行自解释。
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(WEB_SEARCH_ACTION_ID),
            item_id: format!("engine:{}", engine.id),
            input: ActionInput::plain_text(search_text).with_fields(fields),
            display: Some(EntryDisplay {
                title: engine.title.clone(),
                subtitle: Some(subtitle),
                icon: Some(icon),
                badge: None,
                plugin_id: Some(super::PLUGIN_ID.into()),
                plugin_name: Some("网页搜索".into()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: None,
        group_kind: if hit {
            ResultGroupKind::Keyword
        } else {
            ResultGroupKind::InputType
        },
    }
}

/// 分类行：`fields.category` 决定打开哪个分类，点击经「打开分类」动作在
/// 浏览器打开该分类下全部网站。
fn category_row(
    data: &super::model::AppData,
    category: &Category,
    icons_dir: Option<&std::path::Path>,
) -> SearchResult {
    let mut fields = BTreeMap::new();
    fields.insert(CATEGORY_FIELD.to_string(), category.id.clone());
    let count = data
        .sites
        .iter()
        .filter(|site| {
            site.category_id
                .as_deref()
                .unwrap_or(super::model::DEFAULT_CATEGORY_ID)
                == category.id
        })
        .count();
    let subtitle = format!("打开分类下全部 {count} 个网站");
    let icon = super::config::category_icon(category, icons_dir);
    SearchResult {
        id: format!("web:category:{}", category.id),
        title: category.title.clone(),
        subtitle: Some(subtitle.clone()),
        icon: Some(icon.clone()),
        score: CATEGORY_SCORE,
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(WEB_SEARCH_CATEGORY_ACTION_ID),
            item_id: format!("category:{}", category.id),
            input: ActionInput::plain_text("").with_fields(fields),
            display: Some(EntryDisplay {
                title: category.title.clone(),
                subtitle: Some(subtitle),
                icon: Some(icon),
                badge: None,
                plugin_id: Some(super::PLUGIN_ID.into()),
                plugin_name: Some("网页收藏".into()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: None,
        group_kind: ResultGroupKind::Keyword,
    }
}

/// 网站行：`fields.site` 决定打开哪个站，点击直接开首页。
fn site_row(site: &Site, query: &str, icons_dir: Option<&std::path::Path>) -> SearchResult {
    let mut fields = BTreeMap::new();
    fields.insert(SITE_FIELD.to_string(), site.id.clone());
    let subtitle = site.home.clone();
    let icon = super::config::site_icon(site, icons_dir);
    SearchResult {
        id: format!("web:site:{}", site.id),
        title: site.title.clone(),
        subtitle: Some(subtitle.clone()),
        icon: Some(icon.clone()),
        score: SITE_SCORE,
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(WEB_SEARCH_SITE_ACTION_ID),
            item_id: format!("site:{}", site.id),
            input: ActionInput::plain_text(query).with_fields(fields),
            display: Some(EntryDisplay {
                title: site.title.clone(),
                subtitle: Some(subtitle),
                icon: Some(icon),
                badge: None,
                plugin_id: Some(super::PLUGIN_ID.into()),
                plugin_name: Some("网页收藏".into()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: None,
        group_kind: ResultGroupKind::InputType,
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

/// 名称是否命中查询词：字面子串或拼音全拼/首字母匹配。
///
/// 用 [`Searcher::any_field_matches`]：标题字面 + 拼音同时参与打分，
/// 「知乎」可被 `zhihu`/`zh`/`知乎` 命中，`title_matches` 本身不再 lowercase
/// 子串（Searcher 的打分已含大小写无关匹配）。
fn title_matches(searcher: &Searcher, title: &str, query: &str) -> bool {
    searcher.any_field_matches([title], query)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc as StdArc;
    use std::task::{Context as TaskContext, Poll, Waker};

    use flick_domain::{InputSource, QueryGeneration, SearchInputSnapshot};

    use super::*;
    use crate::web_favorite::model::builtin_engines;
    use crate::web_favorite::store::{Store, StoreSlot};

    fn context(text: &str) -> InputContext {
        let snapshot = SearchInputSnapshot::text(text, InputSource::Manual);
        InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot)
    }

    /// 极简阻塞执行器：这些 future 立即就绪，测试内不必引入运行时。
    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::noop();
        let mut cx = TaskContext::from_waker(waker);
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    fn empty_settings() -> ConfigSnapshot {
        ConfigSnapshot::empty()
    }

    #[test]
    fn engine_rows_are_pinned_by_default() {
        let engines = block_on(
            EnginesProvider::new(StdArc::new(StoreSlot::new()))
                .search(&context("rust"), &empty_settings()),
        );
        // 默认只有 Google 常驻；`rust` 不命中任何关键词 → 只有常驻行。
        assert_eq!(engines.len(), 1);
        assert_eq!(engines[0].title, "Google");
    }

    #[test]
    fn engine_row_carries_engine_field_and_current_text() {
        let google = builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置");
        let row = engine_row(&Searcher::shared(), &google, "rust", None);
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
        let bilibili = crate::web_favorite::model::builtin_sites()
            .into_iter()
            .find(|site| site.id == "bilibili")
            .expect("bilibili 为内置站点");
        let row = site_row(&bilibili, "", None);
        let Entry::Invocation(inv) = &row.entry else {
            panic!("结果行必须自带 Action 条目");
        };
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_SITE_ACTION_ID);
        assert_eq!(inv.item_id, "site:bilibili");
        assert_eq!(inv.input.field(SITE_FIELD), Some("bilibili"));
    }

    #[test]
    fn query_narrows_sites_by_title_and_pinyin() {
        let provider = SitesProvider::new(StdArc::new(StoreSlot::new()));
        let by_literal = block_on(provider.search(&context("知乎"), &empty_settings()));
        assert_eq!(by_literal.len(), 1);
        assert_eq!(by_literal[0].title, "知乎");
        // 拼音首字母同样命中。
        let by_initials = block_on(provider.search(&context("zh"), &empty_settings()));
        assert!(
            by_initials.iter().any(|row| row.title == "知乎"),
            "拼音首字母 zh 应命中知乎"
        );
    }

    #[test]
    fn category_rows_open_all_sites_in_category() {
        let slot = StdArc::new(StoreSlot::new());
        slot.set_memory_for_test(Store::in_memory());
        let provider = SitesProvider::new(slot.clone());
        // 默认分类是兜底容器，不应作为搜索结果出现。
        let rows = block_on(provider.search(&context("默认"), &empty_settings()));
        assert!(
            rows.iter().all(|row| row.id != "web:category:default"),
            "默认分类不应出行：{rows:?}"
        );
        // 自定义分类命中时出行，行里带 category 字段。
        slot.get()
            .update(|data| {
                data.categories.push(Category {
                    id: "custom-test".into(),
                    title: "工作".into(),
                    icon: super::super::model::Icon::Template,
                    builtin: false,
                });
                Ok(())
            })
            .expect("加分类");
        let rows = block_on(provider.search(&context("工作"), &empty_settings()));
        assert_eq!(rows.len(), 1, "自定义分类应命中");
        assert_eq!(rows[0].id, "web:category:custom-test");
        let Entry::Invocation(inv) = &rows[0].entry else {
            panic!("分类行必须自带 Action 条目");
        };
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_CATEGORY_ACTION_ID);
        assert_eq!(inv.input.field(CATEGORY_FIELD), Some("custom-test"));
    }

    #[test]
    fn engines_stay_resident_and_keyword_hit_still_rows() {
        let provider = EnginesProvider::new(StdArc::new(StoreSlot::new()));
        // 非常驻引擎靠关键词出行。
        let by_name = block_on(provider.search(&context("ddg"), &empty_settings()));
        assert!(by_name.iter().any(|row| row.title == "DuckDuckGo"));
        assert!(
            by_name.iter().any(|row| row.title == "Google"),
            "常驻引擎始终出行"
        );
    }

    #[test]
    fn engine_row_binds_engine_and_query_in_input() {
        let google = builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置");
        let row = engine_row(&Searcher::shared(), &google, "goo rust", None);
        let Entry::Invocation(inv) = &row.entry else {
            panic!("引擎行应带 Action 条目");
        };
        assert_eq!(inv.item_id, "engine:google");
        assert_eq!(inv.action_id.as_str(), WEB_SEARCH_ACTION_ID);
        assert_eq!(inv.input.field(ENGINE_FIELD), Some("google"));
        assert_eq!(inv.input.text, "rust");
    }
}

#[cfg(test)]
mod keyword_tests {
    use super::*;
    use crate::web_favorite::model::builtin_engines;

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
        assert_eq!(
            strip_keyword(&Searcher::shared(), &g, "谷歌 rust 语言"),
            "rust 语言"
        );
    }

    #[test]
    fn non_keyword_keeps_whole_query_as_search_term() {
        let g = google();
        assert_eq!(strip_keyword(&Searcher::shared(), &g, "rust"), "rust");
        assert_eq!(
            strip_keyword(&Searcher::shared(), &g, "rust 语言"),
            "rust 语言"
        );
    }
}
