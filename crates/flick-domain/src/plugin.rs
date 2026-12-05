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

/// Surface 打开时请求的窗口尺寸（逻辑像素）。
///
/// 只有宿主把 Surface 放进**独立窗口**（`SurfacePlacement::DetachedWindow`，
/// 或用户在面板里 `Ctrl+D` 分离）时才生效；内嵌在搜索面板里时由面板统一决定大小。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceSize {
    /// 期望宽度（逻辑像素）。
    pub width: f32,
    /// 期望高度（逻辑像素）。
    pub height: f32,
}

impl SurfaceSize {
    /// 便捷构造。
    pub fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    /// 把尺寸夹进 `[min, max]`；`min > max` 时以 `max` 为准，保证结果非退化。
    pub fn clamp(self, min: SurfaceSize, max: SurfaceSize) -> Self {
        Self {
            width: self.width.clamp(min.width.min(max.width), max.width),
            height: self.height.clamp(min.height.min(max.height), max.height),
        }
    }
}

/// Surface 打开时请求的窗口位置。
///
/// 位置用「参考点 + 对齐方式」表达，而不是绝对坐标——Wayland 的
/// `xdg_toplevel` 不允许客户端指定坐标（由合成器决定），因此这里只表达意图，
/// 宿主换算成当前后端能做到的最接近结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SurfacePosition {
    /// 左上角对齐光标位置（X11 精确生效；Wayland 降级为光标所在屏居中）。
    #[default]
    Cursor,
    /// 居中于光标所在的那块显示器。
    CursorMonitor,
    /// 居中于主显示器。
    PrimaryMonitor,
}

/// Surface 请求的窗口几何：位置 + 可选尺寸 + 相对参考点的像素偏移。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SurfaceGeometry {
    /// 参考位置。
    pub position: SurfacePosition,
    /// 期望尺寸；`None` 表示沿用宿主默认大小。
    #[serde(default)]
    pub size: Option<SurfaceSize>,
    /// 相对参考点的像素偏移（`position = Cursor` 时生效）。
    #[serde(default)]
    pub offset: Option<(f32, f32)>,
}

impl SurfaceGeometry {
    /// 只指定尺寸（位置沿用光标所在屏居中）。
    pub fn sized(width: f32, height: f32) -> Self {
        Self {
            position: SurfacePosition::CursorMonitor,
            size: Some(SurfaceSize::new(width, height)),
            offset: None,
        }
    }

    /// 只指定位置（尺寸沿用宿主默认值）。
    pub fn at(position: SurfacePosition) -> Self {
        Self {
            position,
            size: None,
            offset: None,
        }
    }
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
    /// 支持的操作系统；空列表表示"全部平台"（如纯逻辑插件）。
    pub supported_os: Vec<OperatingSystem>,
    /// 支持的处理器架构；空列表表示"全部架构"。
    pub supported_architectures: Vec<Architecture>,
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
            supported_os: vec![],
            supported_architectures: vec![],
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }

    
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
    fn manifest_round_trips() {
        let m = sample();
        let json = serde_json::to_string(&m).unwrap();
        let back: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(m, back);
    }
}
