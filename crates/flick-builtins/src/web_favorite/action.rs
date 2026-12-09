//! 网页收藏的动作：按引擎搜索、打开网站、打开管理界面。
//!
//! 「按引擎搜索」与「打开网站」仍是 `ActionVisibility::Internal`：可以被
//! 结果行调用，但不出现在 Flick 的动作搜索结果里（搜索入口由 Provider
//! 提供）。同一个动作靠 `input.fields` 里的 `engine`/`site` 覆盖全部条目，
//! 缺参时返回 `NeedsInput`，面板据此进入补参模式。
//!
//! 「网页收藏」是可见动作（用户在动作列表里直接可搜），只做一件事：
//! 返回 `open_surface("settings")` 打开管理界面。
//!
//! 数据不再来自设置快照，而是插件自管的 [`Store`](super::store::Store)
//! （经 [`StoreSlot`](super::store::StoreSlot) 共享）。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ActionVisibility,
    ConcurrencyPolicy, PluginContext,
};
use flick_runtime::ActionHandler;

use super::config;
use super::model::{Engine, Site};
use super::store::StoreSlot;

/// 按引擎搜索的动作 id。
pub const WEB_SEARCH_ACTION_ID: &str = "flick.builtin.web_favorite.search";
/// 打开网站的动作 id。
pub const WEB_SEARCH_SITE_ACTION_ID: &str = "flick.builtin.web_favorite.site";
/// 打开分类的动作 id。
pub const WEB_SEARCH_CATEGORY_ACTION_ID: &str = "flick.builtin.web_favorite.category";
/// 打开管理界面的动作 id。
pub const OPEN_SETTINGS_ACTION_ID: &str = "flick.builtin.web_favorite.open";
/// 管理界面 surface id。
pub const SETTINGS_SURFACE_ID: &str = "settings";
/// 输入字段名：引擎 id。
pub const ENGINE_FIELD: &str = "engine";
/// 输入字段名：站点 id。
pub const SITE_FIELD: &str = "site";
/// 输入字段名：分类 id。
pub const CATEGORY_FIELD: &str = "category";

/// 缺参时默认作用域名称。
const DEFAULT_LABEL: &str = "网页搜索";
/// 缺参时默认输入框占位。
const DEFAULT_PLACEHOLDER: &str = "输入要搜索的内容…";

/// 一次调用的执行计划：缺参要面板补输入，否则直接打开 URL。
///
/// 拆成纯函数是为了让「读数据 → 算 URL」这段能被单测，调用方不必真的开浏览器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchPlan {
    /// 缺参：让面板进入搜索模式，并把作用域名称显示在输入框左侧。
    Ask {
        /// 作用域名称。
        label: String,
        /// 输入框占位符。
        placeholder: String,
    },
    /// 直接打开该地址。
    Open {
        /// 目标地址。
        url: String,
    },
}

/// 规划一次「按引擎搜索」。
pub fn plan_search(engine: Option<&Engine>, query: &str) -> SearchPlan {
    let Some(engine) = engine else {
        // 没有引擎（或设置的 id 已失效）：退回通用搜索模式，用户补完输入后
        // 动作会再被调用一次，届时仍缺引擎就只能报错——所以这里不猜引擎。
        return SearchPlan::Ask {
            label: DEFAULT_LABEL.to_string(),
            placeholder: DEFAULT_PLACEHOLDER.to_string(),
        };
    };
    if query.trim().is_empty() {
        return SearchPlan::Ask {
            label: engine.title.clone(),
            placeholder: format!("在 {} 搜索…", engine.title),
        };
    }
    SearchPlan::Open {
        url: config::render_template(&engine.template, query),
    }
}

/// 规划一次「打开网站」。
pub fn plan_site(site: Option<&Site>, query: &str) -> SearchPlan {
    let Some(site) = site else {
        return SearchPlan::Ask {
            label: "网站".to_string(),
            placeholder: DEFAULT_PLACEHOLDER.to_string(),
        };
    };
    let query = query.trim();
    SearchPlan::Open {
        url: match site.search.as_deref() {
            Some(template) if !query.is_empty() => config::render_template(template, query),
            _ => site.home.clone(),
        },
    }
}

/// 「按引擎搜索」处理器。
pub struct WebSearchHandler {
    /// 共享自管数据。
    store: Arc<StoreSlot>,
}

impl WebSearchHandler {
    /// 构造处理器。
    pub fn new(store: Arc<StoreSlot>) -> Self {
        Self { store }
    }
}

#[async_trait::async_trait]
impl ActionHandler for WebSearchHandler {
    /// 统一入口：`fields.engine` 存在即点结果行重执行（引擎失效报 `Unavailable`，
    /// 让最近使用清理死条目）；缺引擎则走通用补参。
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let engine_id = request
            .input
            .field(ENGINE_FIELD)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let engine = self.store.get().with(|data| {
            engine_id.and_then(|id| data.engine(id)).cloned()
        });
        if let Some(id) = engine_id
            && engine.is_none()
        {
            return Err(ActionError::Unavailable {
                reason: format!("引擎 {id} 已失效"),
            });
        }
        let plan = plan_search(engine.as_ref(), &request.input.text);
        finish(plan, ENGINE_FIELD, &request.input.text)
    }
}

/// 「打开网站」处理器。
pub struct WebSiteHandler {
    /// 共享自管数据。
    store: Arc<StoreSlot>,
}

impl WebSiteHandler {
    /// 构造处理器。
    pub fn new(store: Arc<StoreSlot>) -> Self {
        Self { store }
    }
}

#[async_trait::async_trait]
impl ActionHandler for WebSiteHandler {
    /// 统一入口：`fields.site` 存在即点结果行重执行（站点失效报 `Unavailable`）。
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let site_id = request
            .input
            .field(SITE_FIELD)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let site = self
            .store
            .get()
            .with(|data| site_id.and_then(|id| data.site(id)).cloned());
        if let Some(id) = site_id
            && site.is_none()
        {
            return Err(ActionError::Unavailable {
                reason: format!("网站 {id} 已失效"),
            });
        }
        let plan = plan_site(site.as_ref(), &request.input.text);
        finish(plan, SITE_FIELD, &request.input.text)
    }
}

/// 「打开分类」处理器：把分类下全部网站按顺序在浏览器打开。
pub struct WebCategoryHandler {
    /// 共享自管数据。
    store: Arc<StoreSlot>,
}

impl WebCategoryHandler {
    /// 构造处理器。
    pub fn new(store: Arc<StoreSlot>) -> Self {
        Self { store }
    }
}

#[async_trait::async_trait]
impl ActionHandler for WebCategoryHandler {
    /// `fields.category` 决定打开哪个分类；分类下没有站点时静默成功
    /// （空分类是合法状态，不必报错打断用户）。
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let category_id = request
            .input
            .field(CATEGORY_FIELD)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(super::model::DEFAULT_CATEGORY_ID);
        let urls = self.store.get().with(|data| {
            let category_exists = data.category(category_id).is_some();
            if !category_exists {
                return None;
            }
            let default_id = super::model::DEFAULT_CATEGORY_ID;
            let urls: Vec<String> = data
                .sites
                .iter()
                .filter(|site| {
                    site.category_id
                        .as_deref()
                        .unwrap_or(default_id)
                        == category_id
                })
                .map(|site| site.home.clone())
                .collect();
            Some(urls)
        });
        let Some(urls) = urls else {
            return Err(ActionError::Unavailable {
                reason: format!("分类 {category_id} 已失效"),
            });
        };
        for url in &urls {
            flick_platform::open_url(url)
                .map_err(|message| ActionError::InvalidInput { message })?;
        }
        // 与「打开网站」同理由：浏览器打开即走，返回 `Url`（空分类返回 `Notice`）。
        if urls.is_empty() {
            return Ok(ActionOutcome::Notice {
                message: "该分类下还没有网站".to_string(),
            });
        }
        Ok(ActionOutcome::Url(
            urls.first().expect("非空已判").clone(),
        ))
    }
}

/// 「打开分类」描述符：内部动作，不参与动作搜索。
pub fn category_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(WEB_SEARCH_CATEGORY_ACTION_ID),
        "打开分类",
        vec!["category".into(), "分类".into()],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.visibility = ActionVisibility::Internal;
    descriptor.input_matchers = vec![flick_domain::InputMatcher::Over {
        label: "打开分类".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    }];
    descriptor
}

/// 「网页收藏」处理器：打开管理界面。
pub struct OpenSettingsHandler;

#[async_trait::async_trait]
impl ActionHandler for OpenSettingsHandler {
    async fn invoke(
        &self,
        _request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        Ok(ActionOutcome::open_surface(SETTINGS_SURFACE_ID))
    }
}

/// 把计划落地：缺参转成 `NeedsInput`，否则打开浏览器。
fn finish(plan: SearchPlan, field: &str, text: &str) -> Result<ActionOutcome, ActionError> {
    match plan {
        SearchPlan::Ask {
            label,
            placeholder,
        } => Ok(ActionOutcome::NeedsInput {
            field: field.to_string(),
            label,
            placeholder,
            // 缺参时把已有文字带回去，用户不必重打。
            prefill: text.trim().to_string(),
        }),
        SearchPlan::Open { url } => {
            flick_platform::open_url(&url)
                .map_err(|message| ActionError::InvalidInput { message })?;
            // 打开浏览器属于「用完即走」：返回 `Url` 而非 `Notice`，
            // 面板据此隐藏窗口、且不额外弹 flick 系统通知（对齐 uTools，
            // 浏览器自身会给出系统级反馈）。
            Ok(ActionOutcome::Url(url))
        }
    }
}

/// 「按引擎搜索」描述符：内部动作，不参与动作搜索。
pub fn search_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(WEB_SEARCH_ACTION_ID),
        "网页搜索",
        vec!["web".into(), "search".into(), "网页".into(), "搜索".into()],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.visibility = ActionVisibility::Internal;
    descriptor.input_matchers = vec![flick_domain::InputMatcher::Over {
        label: "网页搜索".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    }];
    descriptor
}

/// 「打开网站」描述符：内部动作，不参与动作搜索。
pub fn site_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(WEB_SEARCH_SITE_ACTION_ID),
        "打开网站",
        vec!["site".into(), "网站".into(), "网址".into()],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.visibility = ActionVisibility::Internal;
    descriptor.input_matchers = vec![flick_domain::InputMatcher::Over {
        label: "打开网站".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    }];
    descriptor
}

/// 「网页收藏」描述符：可见动作，动作列表里直接可搜。
pub fn open_settings_descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(OPEN_SETTINGS_ACTION_ID),
        "网页收藏",
        vec!["favorite".into(), "bookmark".into(), "收藏".into(), "网页".into()],
        ConcurrencyPolicy::Parallel,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_favorite::model::{builtin_engines, builtin_sites};
    use flick_domain::ActionInput;
    use std::sync::Arc as StdArc;

    fn test_ctx() -> PluginContext {
        PluginContext::new(
            flick_domain::uncancelable(),
            flick_domain::ConfigSnapshot::empty(),
            "flick.builtin.web_favorite",
            StdArc::new(flick_domain::NoopPaths),
        )
    }

    #[test]
    fn empty_query_asks_for_input_with_engine_identity() {
        let engine = builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置");
        let plan = plan_search(Some(&engine), "");
        let SearchPlan::Ask { label, .. } = plan else {
            panic!("空查询应回到补参");
        };
        assert_eq!(label, "Google");
    }

    #[test]
    fn typed_query_opens_engine_url() {
        let engine = builtin_engines()
            .into_iter()
            .find(|e| e.id == "bing")
            .expect("bing 内置");
        assert_eq!(
            plan_search(Some(&engine), "rust 语言"),
            SearchPlan::Open {
                url: "https://www.bing.com/search?q=rust%20%E8%AF%AD%E8%A8%80".to_string()
            }
        );
    }

    #[test]
    fn missing_or_unknown_engine_falls_back_to_generic_prompt() {
        // 没有引擎（用户在「网页搜索」里直接敲了词）：只提示输入的搜索词。
        let plan = plan_search(None, "rust");
        assert!(
            matches!(plan, SearchPlan::Ask { ref label, .. } if label == DEFAULT_LABEL),
            "未知引擎不应猜一个内置项：{plan:?}"
        );
    }

    #[test]
    fn site_opens_home_without_text_and_search_url_with_text() {
        let bilibili = builtin_sites()
            .into_iter()
            .find(|s| s.id == "bilibili")
            .expect("bilibili 内置");
        assert_eq!(
            plan_site(Some(&bilibili), ""),
            SearchPlan::Open {
                url: "https://www.bilibili.com/".to_string()
            }
        );
        assert_eq!(
            plan_site(Some(&bilibili), "rust"),
            SearchPlan::Open {
                url: "https://search.bilibili.com/all?keyword=rust".to_string()
            }
        );
        // 没有站内搜索模板的站点只打开首页。
        let cnki = builtin_sites()
            .into_iter()
            .find(|s| s.id == "cnki")
            .expect("cnki 内置");
        assert_eq!(
            plan_site(Some(&cnki), "论文"),
            SearchPlan::Open {
                url: "https://www.cnki.net/".to_string()
            }
        );
    }

    #[test]
    fn descriptors_are_internal_and_open_is_visible() {
        for descriptor in [
            search_descriptor(),
            site_descriptor(),
            category_descriptor(),
        ] {
            assert_eq!(descriptor.visibility, ActionVisibility::Internal);
            assert!(!descriptor.search_invocable);
        }
        let open = open_settings_descriptor();
        assert_eq!(open.visibility, ActionVisibility::Public);
        // 空输入匹配器列表：不接受任何输入入口，纯跳转。
        assert!(open.input_matchers.is_empty());
    }

    #[tokio::test]
    async fn category_handler_unavailable_for_unknown_category() {
        let handler = WebCategoryHandler::new(Arc::new(StoreSlot::new()));
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(CATEGORY_FIELD.to_string(), "ghost".to_string());
        let request = ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id: ActionId::from_static(WEB_SEARCH_CATEGORY_ACTION_ID),
            input: ActionInput::plain_text("").with_fields(fields),
            source: flick_domain::ActionSource::Ui,
            deadline: flick_domain::Deadline::from_secs(5),
        };
        let err = handler.invoke(request, test_ctx()).await.unwrap_err();
        assert!(matches!(err, ActionError::Unavailable { .. }));
    }

    #[tokio::test]
    async fn search_handler_invoke_with_stale_engine_is_unavailable() {
        let handler = WebSearchHandler::new(Arc::new(StoreSlot::new()));
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(ENGINE_FIELD.to_string(), "does-not-exist".to_string());
        let input = ActionInput::plain_text("rust").with_fields(fields);
        let request = ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id: ActionId::from_static(WEB_SEARCH_ACTION_ID),
            input,
            source: flick_domain::ActionSource::Ui,
            deadline: flick_domain::Deadline::from_secs(5),
        };
        let err = handler.invoke(request, test_ctx()).await.unwrap_err();
        assert!(matches!(err, ActionError::Unavailable { .. }));
    }

    #[tokio::test]
    async fn open_settings_handler_returns_surface_outcome() {
        let handler = OpenSettingsHandler;
        let request = ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id: ActionId::from_static(OPEN_SETTINGS_ACTION_ID),
            input: ActionInput::plain_text(""),
            source: flick_domain::ActionSource::Ui,
            deadline: flick_domain::Deadline::from_secs(5),
        };
        let outcome = handler.invoke(request, test_ctx()).await.expect("打开界面");
        assert_eq!(outcome, ActionOutcome::open_surface(SETTINGS_SURFACE_ID));
    }
}
