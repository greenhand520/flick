//! 宿主侧使用的贡献描述符。
//!
//! `NativeSurfaceMeta` 与 `SurfaceDescriptor` 是插件自报的词汇，已随契约层
//! 搬到 `flick-plugin`；这里只留下宿主内部用的两种。

use serde::{Deserialize, Serialize};

use flick_plugin::{ActionId, ActionVisibility, IconRef, InputSchema};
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
    /// 动作可见性；`Internal` 不进入最近使用。
    #[serde(default)]
    pub visibility: ActionVisibility,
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
    /// 默认是否启用；用户可在设置里按 provider 覆盖。缺省 `true`。
    #[serde(default = "default_true")]
    pub enabled_by_default: bool,
    /// 建议的防抖毫秒数。
    pub debounce_ms: u32,
    /// 建议的结果上限。
    pub max_results: usize,
    /// 结果展示模式；默认聚合网格。
    #[serde(default)]
    pub result_view: SearchResultView,
}

/// serde 默认值：`true`（provider 缺省启用）。
fn default_true() -> bool {
    true
}

pub use flick_plugin::SurfaceDescriptor;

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
            visibility: ActionVisibility::Public,
        };
        let json = serde_json::to_string(&metadata).expect("序列化");
        let back: ActionMetadata = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, metadata);
        assert!(back.aliases.contains(&"打开".to_string()));
    }

    #[test]
    fn action_metadata_carries_visibility() {
        let metadata = ActionMetadata {
            id: ActionId::from_static("x.v1.a"),
            title: "A".to_string(),
            description: String::new(),
            keywords: vec![],
            aliases: vec![],
            category: None,
            icon: None,
            input_schema: InputSchema::empty(),
            visibility: ActionVisibility::Internal,
        };
        let json = serde_json::to_string(&metadata).unwrap();
        let back: ActionMetadata = serde_json::from_str(&json).unwrap();
        assert_eq!(back.visibility, ActionVisibility::Internal);
    }

    #[test]
    fn provider_enabled_by_default_true_and_roundtrips() {
        let descriptor = SearchProviderDescriptor {
            id: "flick.builtin.web-search.provider".to_string(),
            title: "网页搜索".to_string(),
            enabled_by_default: true,
            debounce_ms: 120,
            max_results: 8,
            result_view: SearchResultView::Grid,
        };
        let json = serde_json::to_string(&descriptor).expect("序列化");
        let back: SearchProviderDescriptor = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, descriptor);
        assert!(back.enabled_by_default);
    }

    #[test]
    fn provider_enabled_by_default_defaults_true_when_missing() {
        // 旧序列化不含 enabled_by_default 字段时应默认启用。
        let json = r#"{"id":"p","title":"P","debounce_ms":0,"max_results":5,"result_view":"Grid"}"#;
        let back: SearchProviderDescriptor = serde_json::from_str(json).expect("反序列化");
        assert!(back.enabled_by_default);
    }

    #[test]
    fn provider_ignores_legacy_trigger_field() {
        // 删字段后，旧 JSON 携带的 trigger 应被 serde 忽略。
        let json = r#"{"id":"p","title":"P","trigger":"duck","debounce_ms":0,"max_results":5,"result_view":"Grid"}"#;
        let back: SearchProviderDescriptor = serde_json::from_str(json).expect("反序列化");
        assert!(back.enabled_by_default);
    }

    #[test]
    fn provider_result_view_defaults_to_grid() {
        let descriptor = SearchProviderDescriptor {
            id: "demo.provider".to_string(),
            title: "Demo".to_string(),
            enabled_by_default: true,
            debounce_ms: 0,
            max_results: 10,
            result_view: SearchResultView::default(),
        };
        assert_eq!(descriptor.result_view, SearchResultView::Grid);
    }

}
