//! 搜索结果与搜索请求。

use serde::{Deserialize, Serialize};

use crate::action::ActionInput;
use crate::execution::ExecutionItem;
use crate::id::QueryGeneration;
use crate::input::InputFacetKind;
use crate::invocation::InvocationTarget;
use crate::route::MatchField;
use crate::schema::IconRef;

/// 命中高亮：来自哪个字段、命中的字节区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHighlight {
    /// 命中的声明字段。
    pub field: MatchField,
    /// 起始字节偏移（含）。
    pub start: usize,
    /// 结束字节偏移（不含）。
    pub end: usize,
}

/// 搜索结果的展示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SearchResultView {
    /// 聚合模式：56×56 方块网格。
    #[default]
    Grid,
    /// 列表模式：整行列表，行高 56。
    List,
}

/// 搜索结果来源；只有动态 SearchProvider 的结果会带来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSource {
    /// 来源 Provider id，用于稳定分组。
    pub provider_id: String,
    /// 来源展示名称，用作小节 tag。
    pub title: String,
    /// 该来源声明的展示模式。
    pub view: SearchResultView,
}

/// 搜索结果分组类别（对齐 uTools 的「关键词结果 / 匹配结果」两组）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ResultGroupKind {
    /// 输入首词命中了该动作的关键词（功能指令）。
    Keyword,
    /// 其余按输入类型/模糊匹配召回的结果。
    #[default]
    InputType,
}

/// 结果在面板中落在哪一个展示段，决定显示顺序与回车默认首选。
///
/// 三段按优先级排列（数值越小越靠前）：
/// 1. `Search` —— 关键词命中的结果（`group_kind == Keyword`），归入「搜索结果」；
/// 2. `Match`  —— 其余以网格展示的结果（输入类型命中），归入「匹配结果」；
/// 3. `List`   —— 来自 List Provider 的结果，**一律按 Provider 标题单独成节**
///    （不分「搜索结果/匹配结果」，也不看是否命中关键词）。
///
/// 面板渲染分段与选中/回车必须共用这一判定，保证「看到的第一条」就是
/// 「回车执行的那条」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResultSectionKind {
    /// 搜索结果段（关键词命中，单一网格小节）。
    Search,
    /// 匹配结果段（输入类型命中，单一网格小节）。
    Match,
    /// 列表段（List Provider 结果，按 Provider 标题分节）。
    List,
}

impl SearchResult {
    /// 该结果所属的展示段。见 [`ResultSectionKind`]。
    pub fn section(&self) -> ResultSectionKind {
        // List Provider 的结果优先：无论是否命中关键词，一律按 Provider 标题成节。
        if matches!(self.source.as_ref().map(|s| s.view), Some(SearchResultView::List)) {
            return ResultSectionKind::List;
        }
        // 任何 provider 来源的结果归「搜索结果」段（不因 group_kind=InputType 落入匹配段）。
        if self.source.is_some() {
            return ResultSectionKind::Search;
        }
        if self.group_kind == ResultGroupKind::Keyword {
            ResultSectionKind::Search
        } else {
            ResultSectionKind::Match
        }
    }
}

/// 一条搜索结果。动态 Provider 与静态 Action 共用这一种结果模型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    /// 结果稳定标识（同一次查询内唯一）。
    pub id: String,
    /// 主标题。
    pub title: String,
    /// 副标题/说明。
    pub subtitle: Option<String>,
    /// 图标。
    pub icon: Option<IconRef>,
    /// 排序分数，越大越靠前。
    pub score: f64,
    /// 点击后要调用的目标；每行结果必须自带。
    pub target: InvocationTarget,
    /// 分组名（同组连续展示）。
    pub group: Option<String>,
    /// 高亮信息。
    pub highlight: Option<SearchHighlight>,
    /// 搜索阶段执行项；仅「父 Action 的执行结果」行有值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionItem>,
    /// 该结果消费的最具体输入 facet（图标/分组提示用）。
    #[serde(default)]
    pub facet: Option<InputFacetKind>,
    /// 结果来源；`None` 表示普通 Action 结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SearchSource>,
    /// 该结果属于哪个结果组；决定面板分组与回车优先顺序。
    #[serde(default)]
    pub group_kind: ResultGroupKind,
}

/// 搜索作用域。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchScope {
    /// 全局搜索。
    Global,
    /// 只搜某个插件（插件页）。
    Plugin {
        /// 插件 id。
        plugin_id: String,
    },
    /// 只搜某个 Surface 内部（Scoped Search）。
    Surface {
        /// Surface id。
        surface_id: String,
    },
}

/// 一次搜索请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchRequest {
    /// 查询代次，用于丢弃过期结果。
    pub generation: QueryGeneration,
    /// 查询文本。
    pub query: String,
    /// 作用域。
    pub scope: SearchScope,
    /// 归一化后的输入（含附件、图片）。
    pub input: ActionInput,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::ActionId;

    fn sample_result() -> SearchResult {
        SearchResult {
            id: "app:firefox".to_string(),
            title: "Firefox".to_string(),
            subtitle: Some("浏览器".to_string()),
            icon: Some(IconRef::Path("icons/firefox.svg".to_string())),
            score: 0.92,
            target: InvocationTarget::action(ActionId::from_static("flick.builtin.apps.launch")),
            group: Some("应用".to_string()),
            highlight: Some(SearchHighlight {
                field: MatchField::Name,
                start: 0,
                end: 3,
            }),
            execution: None,
            facet: None,
            source: None,
            group_kind: ResultGroupKind::InputType,
        }
    }

    #[test]
    fn search_result_roundtrips_through_json() {
        let result = sample_result();
        let json = serde_json::to_string(&result).expect("序列化");
        let back: SearchResult = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, result);
    }

    #[test]
    fn result_without_optional_fields_roundtrips() {
        let result = SearchResult {
            id: "x".to_string(),
            title: "X".to_string(),
            subtitle: None,
            icon: None,
            score: 0.0,
            target: InvocationTarget::surface("flick.builtin.apps", "flick.builtin.apps.library"),
            group: None,
            highlight: None,
            execution: None,
            facet: None,
            source: None,
            group_kind: ResultGroupKind::InputType,
        };
        let json = serde_json::to_string(&result).expect("序列化");
        let back: SearchResult = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, result);
    }

    #[test]
    fn search_scope_variants_roundtrip() {
        for scope in [
            SearchScope::Global,
            SearchScope::Plugin {
                plugin_id: "flick.builtin.apps".to_string(),
            },
            SearchScope::Surface {
                surface_id: "flick.builtin.apps.library".to_string(),
            },
        ] {
            let json = serde_json::to_string(&scope).expect("序列化");
            let back: SearchScope = serde_json::from_str(&json).expect("反序列化");
            assert_eq!(back, scope);
        }
    }

    #[test]
    fn search_request_carries_generation_and_scope() {
        let request = SearchRequest {
            generation: QueryGeneration::INITIAL,
            query: "fire".to_string(),
            scope: SearchScope::Global,
            input: ActionInput::plain_text("fire"),
        };
        let json = serde_json::to_string(&request).expect("序列化");
        let back: SearchRequest = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, request);
    }

    #[test]
    fn search_source_roundtrips_and_view_defaults_to_grid() {
        let source = SearchSource {
            provider_id: "flick.builtin.apps.provider".to_string(),
            title: "应用".to_string(),
            view: SearchResultView::List,
        };
        let json = serde_json::to_string(&source).expect("序列化");
        let back: SearchSource = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, source);
        assert_eq!(SearchResultView::default(), SearchResultView::Grid);
    }

    fn with_source(view: SearchResultView, group_kind: ResultGroupKind) -> SearchResult {
        let mut r = sample_result();
        r.source = Some(SearchSource {
            provider_id: "p".into(),
            title: "P".into(),
            view,
        });
        r.group_kind = group_kind;
        r
    }

    #[test]
    fn provider_grid_result_lands_in_search_section() {
        let r = with_source(SearchResultView::Grid, ResultGroupKind::InputType);
        assert_eq!(r.section(), ResultSectionKind::Search);
    }

    #[test]
    fn provider_list_result_lands_in_list_section() {
        let r = with_source(SearchResultView::List, ResultGroupKind::InputType);
        assert_eq!(r.section(), ResultSectionKind::List);
    }

    #[test]
    fn plain_action_input_type_still_match_section() {
        let mut r = sample_result();
        r.source = None;
        r.group_kind = ResultGroupKind::InputType;
        assert_eq!(r.section(), ResultSectionKind::Match);
    }

    #[test]
    fn plain_action_keyword_still_search_section() {
        let mut r = sample_result();
        r.source = None;
        r.group_kind = ResultGroupKind::Keyword;
        assert_eq!(r.section(), ResultSectionKind::Search);
    }
}
