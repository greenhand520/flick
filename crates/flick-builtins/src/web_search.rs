//! 网页搜索内置插件 —— 演示「Provider + Action + 缺参进入面板搜索模式」的完整链路。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    InputContext, PluginContext, PluginKind, PluginManifest, PluginProfile, SearchProviderDescriptor,
    SearchResult,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};
use flick_search::SearchProvider;

/// 网页搜索动作的稳定标识符。
pub const WEB_SEARCH_OPEN_ACTION_ID: &str = "flick.builtin.web_search.open";
/// Provider 标识。
pub const WEB_SEARCH_PROVIDER_ID: &str = "web.duckduckgo";

/// 构造 DuckDuckGo 搜索 URL（参数做最小百分号编码）。
pub fn duckduckgo_url(query: &str) -> String {
    let mut encoded = String::with_capacity(query.len());
    for byte in query.trim().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            b' ' => encoded.push('+'),
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    format!("https://duckduckgo.com/?q={encoded}")
}

/// 动作处理器：有查询词就打开浏览器，没有就向面板请求输入。
pub struct WebSearchHandler;

#[async_trait::async_trait]
impl ActionHandler for WebSearchHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let query = request.input.text.trim().to_string();
        if query.is_empty() {
            // 缺参：让面板进入搜索模式，收集查询词后再提交本动作。
            return Ok(ActionOutcome::NeedsInput {
                field: "query".into(),
                label: "网页搜索".into(),
                placeholder: "输入要搜索的内容…".into(),
                prefill: String::new(),
            });
        }
        let url = duckduckgo_url(&query);
        open_url(&url)?;
        Ok(ActionOutcome::Notice {
            message: format!("已在浏览器打开：{url}"),
        })
    }
}

/// 用系统默认浏览器打开 URL；非 Linux 平台只返回提示。
fn open_url(url: &str) -> Result<(), ActionError> {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| ActionError::InvalidInput {
                message: format!("无法打开浏览器: {error}"),
            })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = url;
        Ok(())
    }
}

/// 动作描述符。
pub fn web_search_descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(WEB_SEARCH_OPEN_ACTION_ID),
        "在 DuckDuckGo 搜索",
        vec!["web".into(), "search".into(), "duck".into(), "网页".into()],
        ConcurrencyPolicy::Parallel,
    )
}

/// 网页搜索插件。
pub struct WebSearchPlugin;

impl Plugin for WebSearchPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.builtin.web_search".into(),
            name: "网页搜索".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["web".into(), "search".into(), "duck".into()],
            profile: PluginProfile {
                description: "使用 DuckDuckGo 搜索网页，演示 Provider 与缺参搜索模式。".into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: web_search_descriptor(),
            handler: Arc::new(WebSearchHandler),
        }]
    }

    /// 插件自带的动态搜索来源：触发词 `duck` 命中时返回一行网页搜索候选。
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        vec![Arc::new(WebSearchProvider::default())]
    }
}

/// 动态搜索来源：触发词为 `duck`，命中后返回一行「搜索」候选。
pub struct WebSearchProvider {
    descriptor: SearchProviderDescriptor,
}

impl Default for WebSearchProvider {
    fn default() -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: WEB_SEARCH_PROVIDER_ID.into(),
                title: "网页搜索".into(),
                trigger: Some("duck".into()),
                debounce_ms: 300,
                max_results: 8,
                result_view: flick_domain::SearchResultView::Grid,
            },
        }
    }
}

#[async_trait::async_trait]
impl SearchProvider for WebSearchProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(&self, context: &InputContext) -> Vec<SearchResult> {
        let query = context.raw_text.trim().to_string();
        if query.is_empty() {
            return Vec::new();
        }
        vec![SearchResult {
            id: "web:duckduckgo:search".into(),
            title: format!("在 DuckDuckGo 搜索「{query}」"),
            subtitle: Some("网页搜索".into()),
            icon: None,
            score: 0.9,
            target: flick_domain::InvocationTarget::action_with_input(
                ActionId::from_static(WEB_SEARCH_OPEN_ACTION_ID),
                flick_domain::ActionInput::plain_text(query),
            ),
            group: Some("网页搜索".into()),
            highlight: None,
            execution: None,
            facet: None,
            source: None,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encodes_spaces_and_keeps_ascii() {
        assert_eq!(duckduckgo_url("a b"), "https://duckduckgo.com/?q=a+b");
        assert_eq!(duckduckgo_url("Rust 语言"), "https://duckduckgo.com/?q=Rust+%E8%AF%AD%E8%A8%80");
    }

    #[test]
    fn provider_returns_search_row_with_action_target() {
        use flick_domain::{InputSource, SearchInputSnapshot};
        let provider = WebSearchProvider::default();
        let snapshot = SearchInputSnapshot::text("duck rust", InputSource::Manual);
        let context = InputContext::from_snapshot(flick_domain::QueryGeneration::INITIAL, &snapshot);
        let rows = block_on(provider.search(&context));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "web:duckduckgo:search");
        assert!(matches!(
            rows[0].target,
            flick_domain::InvocationTarget::Action { .. }
        ));
    }

    /// 插件把 Provider 交给宿主：默认方法被覆盖后应返回一个 DuckDuckGo Provider。
    #[test]
    fn web_search_plugin_exposes_one_provider() {
        let providers = WebSearchPlugin.search_providers();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].descriptor().id, WEB_SEARCH_PROVIDER_ID);
        assert_eq!(providers[0].descriptor().trigger.as_deref(), Some("duck"));
    }

    /// 极简阻塞执行器：测试内不引入 tokio。
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        use std::sync::Arc;
        use std::task::{Context, Poll, Wake, Waker};
        struct W;
        impl Wake for W {
            fn wake(self: Arc<Self>) {}
        }
        let waker = Waker::from(Arc::new(W));
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }
}
