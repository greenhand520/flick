//! 插件可声明的三类贡献描述符。

use serde::{Deserialize, Serialize};

use crate::id::ActionId;
use crate::plugin::{SurfaceKind, SurfacePlacement};
use crate::schema::{IconRef, InputSchema};
use crate::search::SearchResultView;

/// Action 的静态可搜索元数据。与执行 Handler 分离，搜索时不需要实例化 Action。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMetadata {
    /// Action id。
    pub id: ActionId,
    /// 展示标题。
    pub title: String,
    /// 一句话说明。
    pub description: String,
    /// 搜索关键词。
    pub keywords: Vec<String>,
    /// 别名（口语化、同义词）。
    pub aliases: Vec<String>,
    /// 分类，用于分组。
    pub category: Option<String>,
    /// 图标。
    pub icon: Option<IconRef>,
    /// 输入参数声明。
    pub input_schema: InputSchema,
}

/// 动态搜索贡献（如应用列表、网页搜索）的描述符。
///
/// 这里**没有**所属插件字段：归属由宿主在注册时从 `manifest.id` 记录。
/// 删字段而不是「保留 + 校验」，是为了让「插件自述归属」这个错误无法表达。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchProviderDescriptor {
    /// Provider id。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 触发词（例如 `duck`）；为空表示参与全部查询。
    pub trigger: Option<String>,
    /// 建议的防抖毫秒数。
    pub debounce_ms: u32,
    /// 建议的结果上限。
    pub max_results: usize,
    /// 结果展示模式；默认聚合网格。
    #[serde(default)]
    pub result_view: SearchResultView,
    /// 空查询时是否仍参与。
    ///
    /// 默认 `false`：没有输入时不产生任何结果。常驻入口（如搜索引擎列表）
    /// 置位后即使在空输入下也会返回自身行。
    #[serde(default)]
    pub participates_when_empty: bool,
}

/// 插件 Surface 的描述符。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceDescriptor {
    /// Surface id。
    pub id: String,
    /// 所属插件 id。
    pub plugin_id: String,
    /// 展示标题。
    pub title: String,
    /// 形态。
    pub kind: SurfaceKind,
    /// 默认位置。
    pub placement: SurfacePlacement,
    /// 是否作为可搜索目标（支持进入 Scoped Search）。
    pub searches: bool,
}

/// 原生 Surface 的宿主侧元数据。
///
/// 声明式 UI 删除后，Surface 标题、形态、位置与搜索配置均由原生注册项提供，
/// 不再来自插件 manifest。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSurfaceMeta {
    /// 展示标题。
    pub title: String,
    /// Surface 形态。
    pub kind: SurfaceKind,
    /// 默认宿主位置。
    pub placement: SurfacePlacement,
    /// 是否需要宿主搜索框。
    pub needs_search: bool,
    /// 搜索框占位提示；`None` 时宿主回退为 `"搜索"`。
    pub search_placeholder: Option<String>,
    /// 打开时请求的窗口尺寸与位置；`None` 时由宿主按默认布局决定。
    #[serde(default)]
    pub geometry: Option<crate::plugin::SurfacePosition>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_metadata_roundtrips_and_matches_alias() {
        let metadata = ActionMetadata {
            id: ActionId::from_static("flick.builtin.apps.launch"),
            title: "启动应用".to_string(),
            description: "按名称启动已安装的应用".to_string(),
            keywords: vec!["app".to_string(), "launch".to_string()],
            aliases: vec!["打开".to_string()],
            category: Some("应用".to_string()),
            icon: Some(IconRef::Svg("<svg/>".to_string())),
            input_schema: InputSchema::empty(),
        };
        let json = serde_json::to_string(&metadata).expect("序列化");
        let back: ActionMetadata = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, metadata);
        assert!(back.aliases.contains(&"打开".to_string()));
    }

    #[test]
    fn search_provider_trigger_is_optional() {
        let descriptor = SearchProviderDescriptor {
            id: "flick.builtin.web-search.provider".to_string(),
            title: "网页搜索".to_string(),
            trigger: None,
            debounce_ms: 120,
            max_results: 8,
            result_view: SearchResultView::Grid,
            participates_when_empty: false,
        };
        let json = serde_json::to_string(&descriptor).expect("序列化");
        let back: SearchProviderDescriptor = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, descriptor);
        assert!(back.trigger.is_none());
    }

    #[test]
    fn provider_result_view_defaults_to_grid() {
        let descriptor = SearchProviderDescriptor {
            id: "demo.provider".to_string(),
            title: "Demo".to_string(),
            trigger: None,
            debounce_ms: 0,
            max_results: 10,
            result_view: SearchResultView::default(),
            participates_when_empty: false,
        };
        assert_eq!(descriptor.result_view, SearchResultView::Grid);
    }

    #[test]
    fn surface_descriptor_roundtrips() {
        let descriptor = SurfaceDescriptor {
            id: "flick.builtin.apps.library".to_string(),
            plugin_id: "flick.builtin.apps".to_string(),
            title: "应用列表".to_string(),
            kind: SurfaceKind::Panel,
            placement: SurfacePlacement::BelowSearchBox,
            searches: true,
        };
        let json = serde_json::to_string(&descriptor).expect("序列化");
        let back: SurfaceDescriptor = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, descriptor);
        assert!(back.searches);
    }
}
