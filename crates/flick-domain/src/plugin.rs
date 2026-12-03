//! 插件元数据（纯数据、可序列化；UI 与外壳可复用）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PluginKind {
    #[default]
    BuiltInRust,
    ExtRust,
    Wasm,
}

/// 插件可运行的操作系统。
///
/// 固定为四个值：Linux / Windows / macOS / Other（其他系统统一归入 `Other`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OperatingSystem {
    Linux,
    Windows,
    #[serde(rename = "macos")]
    MacOs,
    #[default]
    Other,
}

/// 处理器架构。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Architecture {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    System,
    Apps,
    Files,
    Developer,
    Productivity,
    Media,
    Network,
    Text,
    Translation,
    Capture,
    Window,
    Security,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExecutionMode {
    #[default]
    Local,
    Remote,
    Hybrid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PluginProfile {
    pub description: String,
    pub categories: Vec<Category>,
    pub tags: Vec<String>,
    pub languages: Vec<String>,
    pub execution: ExecutionMode,
    pub data_handling: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DependencyRequirement {
    Required,
    Optional,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDependency {
    pub plugin_id: String,
    pub requirement: DependencyRequirement,
}

/// 单个插件依赖的解析结果。
///
/// 只供宿主与诊断命令（`flick doctor`）使用；按 C3 约束，
/// 插件自身无法获取这份信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyStatus {
    /// 被依赖的插件 id。
    pub plugin_id: String,
    /// 声明时的必需/可选。
    pub requirement: DependencyRequirement,
    /// 该依赖当前是否可用（已注册，且它自己的必需依赖也满足）。
    pub available: bool,
}

/// 一次插件注册失败的展示记录。
///
/// 只保留 UI 需要的稳定字段：契约层的 `PluginRegistrationError` 是
/// Rust 枚举，不适合跨 IPC；这里保存宿主已经生成好的中文摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRegistrationFailure {
    /// 发生失败的插件 id；manifest 为空时回退为 `"unknown"`。
    pub plugin_id: String,
    /// 展示名；`PluginManifest::name` 为空时回退 `plugin_id`。
    pub name: String,
    /// 已生成好的中文摘要，不包含时间与原始 Debug。
    pub summary: String,
}

// 设置相关的声明类型已在 `crate::settings` 定义；此处重新导出以保持
// `flick_domain::plugin::SettingDecl` 等旧路径可用（见设计文档 C2）。
pub use crate::capability::{CapabilityDependency, CapabilityDescriptor};
use crate::settings::SettingDecl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceKind {
    Panel,
    Overlay,
    Dialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SurfacePlacement {
    #[default]
    BelowSearchBox,
    DetachedWindow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaceDecl {
    pub id: String,
    pub title: String,
    pub kind: SurfaceKind,
    pub default_placement: SurfacePlacement,
    /// 该 Surface 是否需要宿主搜索框（逐 Surface 声明，默认 false）。
    /// 生效值为 `本字段 || PluginManifest::needs_search`。
    #[serde(default)]
    pub needs_search: bool,
    /// 搜索框的灰色占位提示文字；`None` 时宿主回退为 `"搜索"`。
    #[serde(default)]
    pub search_placeholder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    /// 插件作者（必填；建议使用可展示的单一作者名）。
    pub author: String,
    pub version: String,
    pub kind: PluginKind,
    pub keywords: Vec<String>,
    /// 插件图标。内置 Rust 插件可填内嵌 SVG 或相对可执行文件的图片路径；
    /// 推荐 SVG 或 `.svg` 文件，可省略。WASM 插件的图标规则后续定义。
    #[serde(default)]
    pub icon: Option<String>,
    pub profile: PluginProfile,
    /// 插件声明的权限。当前仅作声明，具体鉴权由宿主执行。
    #[serde(default)]
    pub permissions: Vec<String>,
    pub plugin_dependencies: Vec<PluginDependency>,
    pub settings: Vec<SettingDecl>,
    pub surfaces: Vec<UiSurfaceDecl>,
    /// 支持的操作系统；空列表表示"全部平台"（如纯逻辑插件）。
    pub supported_os: Vec<OperatingSystem>,
    /// 支持的处理器架构；空列表表示"全部架构"。
    pub supported_architectures: Vec<Architecture>,
    /// 插件级搜索框默认值（兼容旧清单）。逐 Surface 声明建议改用
    /// `UiSurfaceDecl::needs_search`；生效时二者取 OR。
    #[serde(default)]
    pub needs_search: bool,
    /// 该插件提供的能力（Capability，Phase 5）。
    #[serde(default)]
    pub capabilities: Vec<CapabilityDescriptor>,
    /// 该插件声明依赖的其它插件能力（Phase 5）。
    #[serde(default)]
    pub capability_dependencies: Vec<CapabilityDependency>,
}

impl PluginManifest {
    /// 该插件是否声明支持给定平台。
    ///
    /// 语义与 `file_extensions` 一致：**空列表 = 不限**。
    pub fn supports_platform(&self, os: OperatingSystem, arch: Architecture) -> bool {
        let os_ok = self.supported_os.is_empty() || self.supported_os.contains(&os);
        let arch_ok =
            self.supported_architectures.is_empty() || self.supported_architectures.contains(&arch);
        os_ok && arch_ok
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PluginManifest {
        PluginManifest {
            id: "demo.plugin".into(),
            name: "Demo".into(),
            author: "Demo Author".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: true,
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }

    
    }

    #[test]
    fn needs_search_defaults_to_false_when_missing() {
        let value = serde_json::to_value(sample()).unwrap();
        let mut object = value.as_object().unwrap().clone();
        object.remove("needs_search");
        let back: PluginManifest =
            serde_json::from_value(serde_json::Value::Object(object)).unwrap();
        assert!(!back.needs_search);
    }

    #[test]
    fn icon_and_permissions_default_when_missing() {
        let value = serde_json::to_value(sample()).unwrap();
        let mut object = value.as_object().unwrap().clone();
        object.remove("icon");
        object.remove("permissions");
        let back: PluginManifest =
            serde_json::from_value(serde_json::Value::Object(object)).unwrap();
        assert!(back.icon.is_none());
        assert!(back.permissions.is_empty());
    }

    #[test]
    fn needs_search_round_trips() {
        let m = sample();
        let json = serde_json::to_string(&m).unwrap();
        let back: PluginManifest = serde_json::from_str(&json).unwrap();
        assert!(back.needs_search);
        assert_eq!(m, back);
    }
}
