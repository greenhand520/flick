//! 网页搜索插件的集成测试：搜索来源的引擎/网站行与两个内部动作。
//!
//! 动作在「有查询词」时会调用宿主注入的链接打开器（`PluginPlatform::open_url`）；
//! 默认运行时装的是空实现，测试不会拉起浏览器。即便将来换成系统实现，
//! 这里也只走「缺参」路径：引擎行的 `text` 为空时动作回 `NeedsInput`。
//! 网站行一律直接打开链接（需求如此），测试只检查它携带的目标字段。

use flick_domain::{
    ActionOutcome, ActionRequest, Deadline, InputContext, InputSource, QueryGeneration,
    SearchInputSnapshot, SearchResult,
};
use flick_runtime::ActionRuntime;

/// 注册全部内置插件后的运行时。
async fn runtime() -> ActionRuntime {
    let runtime = ActionRuntime::default();
    flick_builtins::register_builtin(&runtime).await;
    runtime
}

fn context(text: &str) -> InputContext {
    let snapshot = SearchInputSnapshot::text(text, InputSource::Manual);
    InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot)
}

/// 取出某一行；缺行时打印全部 id 便于定位。
fn row<'a>(rows: &'a [SearchResult], id: &str) -> &'a SearchResult {
    rows.iter().find(|row| row.id == id).unwrap_or_else(|| {
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        panic!("缺少结果行 {id}；实际为 {ids:?}")
    })
}
/// 空输入不查询任何 Provider：入口由动作搜索提供，不出引擎/网站行。
#[tokio::test]
async fn empty_query_returns_no_engine_or_site_rows() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("")).await;

    assert!(
        rows.iter().all(|row| !row.id.starts_with("web:")),
        "空输入不应出现引擎/网站行，实际为 {rows:?}"
    );
}

/// 引擎默认常驻（仅 google）：输入文字后列出，且行内带上当前查询词与引擎 id。
/// 其余引擎只在关键词命中时出现（见 keyword_hit 相关用例）。
#[tokio::test]
async fn engines_stay_listed_and_carry_current_query() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("rust")).await;

    let engine_row = row(&rows, "web:engine:google");
    let flick_domain::Entry::Invocation(flick_domain::EntryInvocation { input, .. }) =
        &engine_row.entry
    else {
        panic!("引擎行应指向 Action");
    };
    assert_eq!(input.text, "rust");
    assert_eq!(input.field("engine"), Some("google"));

    // 未设常驻且未命中关键词的引擎不应出现。
    assert!(
        !rows.iter().any(|row| row.id == "web:engine:bing"),
        "非常驻引擎不应在普通查询时列出"
    );
}

/// 网站行按名称收窄；行里带 `site` 字段与当前查询词。
#[tokio::test]
async fn query_narrows_sites_and_carries_site_field() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("知网")).await;

    let sites: Vec<&str> = rows
        .iter()
        .filter(|row| row.id.starts_with("web:site:"))
        .map(|row| row.id.as_str())
        .collect();
    assert_eq!(sites, vec!["web:site:cnki"]);

    let flick_domain::Entry::Invocation(flick_domain::EntryInvocation { input, .. }) =
        &row(&rows, "web:site:cnki").entry
    else {
        panic!("网站行应指向 Action");
    };
    assert_eq!(input.field("site"), Some("cnki"));
    assert_eq!(input.text, "知网");
}

/// 没有查询词时动作回 `NeedsInput`，作用域名与图标由宿主按插件注册信息渲染，
/// 结果里只带作用域名称。
#[tokio::test]
async fn engine_action_without_text_asks_for_input_with_engine_label() {
    let runtime = runtime().await;
    let action_id = flick_domain::ActionId::from_static("flick.builtin.web_favorite.search");
    let mut input = flick_domain::ActionInput::plain_text("");
    input
        .fields
        .insert("engine".to_string(), "google".to_string());

    let outcome = runtime
        .invoke(ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id,
            input,
            source: flick_domain::ActionSource::Ui,
            deadline: Deadline::from_secs(5),
        })
        .await;
    match outcome {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::NeedsInput {
            field, label, ..
        }) => {
            assert_eq!(field, "engine");
            assert_eq!(label, "Google");
        }
        other => panic!("应为 NeedsInput，实际为 {other:?}"),
    }
}

/// 未知引擎 id 退回通用搜索模式，不猜某个引擎。
#[tokio::test]
async fn unknown_engine_falls_back_to_generic_scope() {
    let runtime = runtime().await;
    let action_id = flick_domain::ActionId::from_static("flick.builtin.web_favorite.search");
    let mut input = flick_domain::ActionInput::plain_text("");
    input
        .fields
        .insert("engine".to_string(), "gone".to_string());

    let outcome = runtime
        .invoke(ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id,
            input,
            source: flick_domain::ActionSource::Ui,
            deadline: Deadline::from_secs(5),
        })
        .await;
    match outcome {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(
            flick_domain::ActionError::Unavailable { .. },
        )) => {}
        other => panic!("引擎失效应为 Unavailable，实际为 {other:?}"),
    }
}

/// Provider 经插件注册进入目录，两个来源都在，且两个动作都是 Internal。
#[tokio::test]
async fn providers_are_registered_through_plugin() {
    use flick_domain::PluginCatalog;

    let runtime = runtime().await;
    let snapshot = runtime.plugins_snapshot();
    let contributions = snapshot
        .contributions("flick.builtin.web_favorite")
        .expect("网页搜索插件存在");
    let ids: Vec<&str> = contributions
        .providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "flick.builtin.web_favorite.engines",
            "flick.builtin.web_favorite.sites"
        ]
    );
    for provider in &contributions.providers {
        assert!(provider.enabled_by_default);
    }
    let actions: Vec<&str> = contributions
        .actions
        .iter()
        .map(|action| action.id.as_str())
        .collect();
    assert!(actions.contains(&"flick.builtin.web_favorite.search"));
    assert!(actions.contains(&"flick.builtin.web_favorite.site"));
}

/// 内部动作不出现在普通动作搜索里。
#[tokio::test]
async fn internal_actions_are_not_searchable() {
    let runtime = runtime().await;
    let route = runtime
        .route("网页搜索", flick_domain::InputType::PlainText)
        .await;
    assert!(
        !route
            .iter()
            .any(|item| item.action_id.as_str() == "flick.builtin.web_favorite.search"),
        "内部动作不应参与动作搜索"
    );
}

/// 命中关键词（`goo`）后点击引擎行：因为缺搜索词，动作必须回 `NeedsInput`
/// 进入搜索模式，而不是把关键词当搜索词直接开浏览器。
#[tokio::test]
async fn keyword_hit_engine_row_enters_search_mode_instead_of_opening() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("goo")).await;
    let google = row(&rows, "web:engine:google");

    let flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
        action_id, input, ..
    }) = &google.entry
    else {
        panic!("引擎行应指向 Action");
    };
    // 命中关键词后行里不再带文本，动作据此进入补参模式。
    assert_eq!(input.text, "", "命中关键词应剥离搜索词");
    assert_eq!(input.field("engine"), Some("google"));

    let outcome = runtime
        .invoke(ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id: action_id.clone(),
            input: input.clone(),
            source: flick_domain::ActionSource::Ui,
            deadline: Deadline::from_secs(5),
        })
        .await;
    match outcome {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::NeedsInput { label, .. }) => {
            assert_eq!(label, "Google")
        }
        other => panic!("命中关键词应进入搜索模式(NeedsInput)，实际为 {other:?}"),
    }
}

/// 拼音命中也进搜索模式（`gu` → 谷歌）。
#[tokio::test]
async fn pinyin_keyword_hit_enters_search_mode() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("guge")).await;
    let google = row(&rows, "web:engine:google");
    let flick_domain::Entry::Invocation(flick_domain::EntryInvocation { input, .. }) =
        &google.entry
    else {
        panic!("引擎行应指向 Action");
    };
    assert_eq!(input.text, "", "拼音命中关键词也应剥离搜索词");
}

/// 命中关键词的引擎行应归入「关键词结果」组（group_kind=Keyword），
/// 从而回车默认落到它，而不是被别的动作抢走。
#[tokio::test]
async fn keyword_hit_engine_row_is_keyword_group() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("goo")).await;
    let google = row(&rows, "web:engine:google");
    assert_eq!(
        google.group_kind,
        flick_domain::ResultGroupKind::Keyword,
        "命中关键词的引擎行应进关键词组"
    );
}

/// 未命中关键词（`rust` 且引擎常驻）：行里保留整条文本，点击直接开浏览器搜它。
#[tokio::test]
async fn non_keyword_engine_row_carries_full_text() {
    let runtime = runtime().await;
    let rows = runtime.search_providers(&context("rust")).await;
    let google = row(&rows, "web:engine:google");
    let flick_domain::Entry::Invocation(flick_domain::EntryInvocation { input, .. }) =
        &google.entry
    else {
        panic!("引擎行应指向 Action");
    };
    assert_eq!(input.text, "rust", "真搜索词应原样保留");
    assert_eq!(
        google.group_kind,
        flick_domain::ResultGroupKind::InputType,
        "常驻引擎行不应进关键词组"
    );
}
