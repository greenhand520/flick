//! 网页搜索的两个动作：按引擎搜索、打开网站。
//!
//! 两者都是 `ActionVisibility::Internal`：可以注册、可以被结果行调用，但不会
//! 出现在 Flick 的动作搜索结果里（搜索入口由常驻 Provider 提供）。同一个动作
//! 通过 `input.fields` 里的引擎/站点 id 覆盖全部内置项与自定义项——引擎的
//! 名称由动作在缺参时动态返回，不靠注册多个动作。

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ActionVisibility,
    ConcurrencyPolicy, ConfigSnapshot, PluginContext,
};
use flick_runtime::ActionHandler;

use super::config;

/// 按引擎搜索的动作 id。
pub const WEB_SEARCH_ACTION_ID: &str = "flick.builtin.web_search.search";
/// 打开网站的动作 id。
pub const WEB_SEARCH_SITE_ACTION_ID: &str = "flick.builtin.web_search.site";
/// 输入字段名：引擎 id。
pub const ENGINE_FIELD: &str = "engine";
/// 输入字段名：站点 id。
pub const SITE_FIELD: &str = "site";

/// 缺参时默认作用域名称。
const DEFAULT_LABEL: &str = "网页搜索";
/// 缺参时默认输入框占位。
const DEFAULT_PLACEHOLDER: &str = "输入要搜索的内容…";

/// 一次调用的执行计划：缺参要面板补输入，否则直接打开 URL。
///
/// 拆成纯函数是为了让「读设置 → 算 URL」这段能被单测，调用方不必真的开浏览器。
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
pub fn plan_search(settings: &ConfigSnapshot, engine_id: Option<&str>, query: &str) -> SearchPlan {
    let Some(engine) = engine_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|id| config::find_engine(settings, id))
    else {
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
        url: engine.url_for(query),
    }
}

/// 规划一次「打开网站」。
pub fn plan_site(settings: &ConfigSnapshot, site_id: Option<&str>, query: &str) -> SearchPlan {
    let Some(site) = site_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|id| config::find_site(settings, id))
    else {
        return SearchPlan::Ask {
            label: "网站".to_string(),
            placeholder: DEFAULT_PLACEHOLDER.to_string(),
        };
    };
    SearchPlan::Open {
        url: site.url_for(query),
    }
}

/// 「按引擎搜索」处理器。
pub struct WebSearchHandler;

#[async_trait::async_trait]
impl ActionHandler for WebSearchHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let plan = plan_search(
            &ctx.settings,
            request.input.field(ENGINE_FIELD),
            &request.input.text,
        );
        finish(plan, ENGINE_FIELD, &request.input.text)
    }
}

/// 「打开网站」处理器。
pub struct WebSiteHandler;

#[async_trait::async_trait]
impl ActionHandler for WebSiteHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let plan = plan_site(
            &ctx.settings,
            request.input.field(SITE_FIELD),
            &request.input.text,
        );
        finish(plan, SITE_FIELD, &request.input.text)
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
            flick_domain::open_url(&url)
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
        label: "网页搜索".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    }];
    descriptor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(values: &[(&str, &str)]) -> ConfigSnapshot {
        ConfigSnapshot {
            namespace: "flick.builtin.web_search".to_string(),
            revision: 1,
            values: values
                .iter()
                .map(|(key, value)| {
                    (
                        (*key).to_string(),
                        flick_domain::SettingValue::String((*value).to_string()),
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn empty_query_asks_for_input_with_engine_identity() {
        let plan = plan_search(&settings(&[]), Some("google"), "");
        let SearchPlan::Ask { label, .. } = plan else {
            panic!("空查询应回到补参");
        };
        assert_eq!(label, "Google");
    }

    #[test]
    fn typed_query_opens_engine_url() {
        let plan = plan_search(&settings(&[]), Some("bing"), "rust 语言");
        assert_eq!(
            plan,
            SearchPlan::Open {
                url: "https://www.bing.com/search?q=rust%20%E8%AF%AD%E8%A8%80".to_string()
            }
        );
    }

    #[test]
    fn engine_template_from_settings_wins() {
        let plan = plan_search(
            &settings(&[("engine_google", "https://g.example/s?q={query}")]),
            Some("google"),
            "rust",
        );
        assert_eq!(
            plan,
            SearchPlan::Open {
                url: "https://g.example/s?q=rust".to_string()
            }
        );
    }

    #[test]
    fn missing_or_unknown_engine_falls_back_to_generic_prompt() {
        for engine in [None, Some("nope")] {
            let plan = plan_search(&settings(&[]), engine, "rust");
            assert!(
                matches!(plan, SearchPlan::Ask { ref label, .. } if label == DEFAULT_LABEL),
                "未知引擎不应猜一个内置项：{plan:?}"
            );
        }
    }

    #[test]
    fn site_opens_home_without_text_and_search_url_with_text() {
        assert_eq!(
            plan_site(&settings(&[]), Some("bilibili"), ""),
            SearchPlan::Open {
                url: "https://www.bilibili.com/".to_string()
            }
        );
        assert_eq!(
            plan_site(&settings(&[]), Some("bilibili"), "rust"),
            SearchPlan::Open {
                url: "https://search.bilibili.com/all?keyword=rust".to_string()
            }
        );
        // 没有站内搜索模板的站点只打开首页。
        assert_eq!(
            plan_site(&settings(&[]), Some("cnki"), "论文"),
            SearchPlan::Open {
                url: "https://www.cnki.net/".to_string()
            }
        );
    }

    #[test]
    fn site_url_comes_from_settings() {
        assert_eq!(
            plan_site(
                &settings(&[("site_dxy", "https://dxy.example/")]),
                Some("dxy"),
                ""
            ),
            SearchPlan::Open {
                url: "https://dxy.example/".to_string()
            }
        );
    }

    #[test]
    fn descriptors_are_internal_and_not_search_invocable() {
        for descriptor in [search_descriptor(), site_descriptor()] {
            assert_eq!(descriptor.visibility, ActionVisibility::Internal);
            assert!(!descriptor.search_invocable);
        }
    }
}
