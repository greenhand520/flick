//! 插件可声明的 Surface 描述符。

use serde::{Deserialize, Serialize};

use crate::plugin::{SurfaceKind, SurfacePlacement};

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
