//! 插件可声明的三类贡献描述符。

use serde::{Deserialize, Serialize};

use crate::action::ActionVisibility;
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
    /// 是否作为该插件的「设置界面」（供设置页显示「打开设置界面」入口）。
    #[serde(default)]
    pub settings_surface: bool,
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
    /// 是否作为该插件的「设置界面」。
    ///
    /// 为 `true` 时，宿主设置页会在该插件的设置分组上显示一个「打开设置界面」
    /// 按钮，点击后直接打开本 Surface——用于声明式设置项（`settings_declarations`）
    /// 表达不了的复杂设置界面。默认 `false`。
    #[serde(default)]
    pub settings_surface: bool,
    /// 是否在面板底部显示三格底栏（左状态 / 中信息 / 右帮助）。
    ///
    /// 创建 Surface 之前声明，运行期不可切换。为 `true` 时插件可在自己的
    /// 视图里通过 `NativeSurfaceHost::set_status/set_message/set_hint` 写入内容。
    #[serde(default)]
    pub footer: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_surface_meta_footer_defaults_to_false() {
        let json = r#"{
            "title": "Page",
            "kind": "Panel",
            "placement": "BelowSearchBox",
            "needs_search": false,
            "search_placeholder": null
        }"#;
        let meta: NativeSurfaceMeta = serde_json::from_str(json).unwrap();
        assert!(!meta.footer);
    }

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

    #[test]
    fn surface_descriptor_roundtrips() {
        let descriptor = SurfaceDescriptor {
            id: "flick.builtin.apps.library".to_string(),
            plugin_id: "flick.builtin.apps".to_string(),
            title: "应用列表".to_string(),
            kind: SurfaceKind::Panel,
            placement: SurfacePlacement::BelowSearchBox,
            searches: true,
            settings_surface: false,
        };
        let json = serde_json::to_string(&descriptor).expect("序列化");
        let back: SurfaceDescriptor = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, descriptor);
        assert!(back.searches);
    }
}
