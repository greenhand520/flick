//! 插件元数据（纯数据、可序列化；UI 与外壳可复用）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PluginKind {
    #[default]
    BuiltInRust,
    ExtRust,
    /// 实现了 ipc 协议的子进程插件，生命周期完全受 flick 控制
    SubProcess,
    /// 额外的进程，可能是一个已经在运行的程序，只不过实现了 ipc 协议罢了
    ExtProcess
}

impl PluginKind {
    /// 这个插件的 Surface 是否在**插件自己的进程**里渲染。
    ///
    /// 进程内插件（`BuiltInRust` / `ExtRust`）把视图直接注册进宿主的
    /// `NativeSurfaceRegistry`，宿主自己画；进程外插件（`SubProcess` /
    /// `ExtProcess`）只把 Surface 的元数据交给宿主，真正的窗口由插件进程
    /// 用 IPC 的 `OpenWindow` 打开。
    ///
    /// 这个判定必须在**创建 Surface 之前**就有答案：宿主根据它决定这次是
    /// 自己建视图，还是把窗口交给插件进程。
    pub fn renders_in_plugin_process(self) -> bool {
        matches!(self, Self::SubProcess | Self::ExtProcess)
    }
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

/// Surface 尺寸下限（逻辑像素）：宽高都不得小于该值。
pub const SURFACE_MIN_SIDE: f32 = 200.0;

/// Surface 打开时请求的窗口位置、尺寸与偏移。
///
/// 一个枚举同时表达「参考点」与「宽高」，避免调用方在多个平行 `Option`
/// 之间对齐：每个变体的第一个参数是参考点，第二个是 `(宽, 高)`。两者都可
/// 省略，省略时取该模式的默认值（默认显示器 / 宿主默认尺寸）。
///
/// - `Cursor(偏移, 宽高)`：**内容区**左上角贴住光标再加偏移（独立窗口的顶栏、
///   内边距与底栏不算在内）；参考点是光标。
/// - `CursorMonitor(显示器原点, 宽高)`：居中于光标所在屏；原点只在探测不到光标时
///   作为回退参考。
/// - `PrimaryMonitor(显示器原点, 宽高)`：语义同 `CursorMonitor` —— 客户端无法要求
///   落屏，声明主屏的窗口在 GNOME 下仍会出现在指针所在屏；保留该变体是为了将来
///   接入合成器扩展后能表达「主屏」，当前唯一差别是回退时优先用主屏原点。
///
/// # Wayland 限制
///
/// `xdg_toplevel` 没有「窗口属于哪块输出」的协议字段，客户端也无法指定绝对
/// 坐标：新窗口落在哪块屏由合成器决定（GNOME/Mutter 按指针所在屏放置）。因此
/// 本枚举在 Wayland 下决定的是**尺寸上限与屏内偏移的参考系**，不保证落点。
/// 宿主若要精确落屏，只能靠合成器扩展（GNOME Shell 扩展）；layer-shell 在
/// GNOME 下不可用（不提供 `zwlr_layer_shell_v1`）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SurfacePosition {
    /// 内容区左上角对齐光标位置，叠加偏移。
    Cursor(Option<(f32, f32)>, Option<(f32, f32)>),
    /// 居中于光标所在的那块显示器（默认）。
    CursorMonitor(Option<(f32, f32)>, Option<(f32, f32)>),
    /// 主显示器；Wayland 下无法强制落屏，见上面的限制说明。
    PrimaryMonitor(Option<(f32, f32)>, Option<(f32, f32)>),
}

impl SurfacePosition {
    /// 只声明尺寸：位置沿用光标所在屏居中。
    pub fn sized(width: f32, height: f32) -> Self {
        Self::CursorMonitor(None, Some((width, height)))
    }

    /// 请求的**内容区**尺寸；`None` 表示沿用宿主默认大小。
    ///
    /// 独立窗口形态会在内容区之外再加顶栏、下内边距与底栏，内嵌形态的搜索行同样
    /// 不占这份预算。两种形态**不保证严格等高**：内嵌把 Surface 放在「屏高 - 顶部
    /// 留白 - 底部安全区」之内（要给下方搜索面板让位）；独立窗口是顶层窗口，上限
    /// 取整屏高度，再压到内嵌的默认内容预算。
    pub fn size(self) -> Option<SurfaceSize> {
        let (_, size) = match self {
            Self::Cursor(offset, size)
            | Self::CursorMonitor(offset, size)
            | Self::PrimaryMonitor(offset, size) => (offset, size),
        };
        size.map(|(width, height)| SurfaceSize::new(width, height))
    }

    /// 贴光标时的偏移；其余模式没有偏移概念。
    pub fn cursor_offset(self) -> Option<(f32, f32)> {
        match self {
            Self::Cursor(offset, _) => offset,
            _ => None,
        }
    }

    /// 目标显示器的逻辑原点；`Cursor` 以光标为参考点，没有显示器原点。
    pub fn monitor_origin(self) -> Option<(f32, f32)> {
        match self {
            Self::CursorMonitor(origin, _) | Self::PrimaryMonitor(origin, _) => origin,
            Self::Cursor(..) => None,
        }
    }
}

/// 插件进程的启动策略。
///
/// 写在 `PluginManifest` 上而不是另起一份 profile 表：`PluginManifest` 本身就是
/// `manifest.toml` 的反序列化目标，声明与代码因此不会各说各话。
///
/// 进程内插件（`PluginKind::BuiltInRust`）忽略此字段——它没有进程可拉。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginStartup {
    /// 首次被调用时才拉起（默认）。
    #[default]
    Lazy,
    /// 宿主启动时一并拉起。
    Eager,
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
    /// 进程启动策略；旧 manifest 不写即为 [`PluginStartup::Lazy`]。
    #[serde(default)]
    pub startup: PluginStartup,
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

    #[test]
    fn only_process_kinds_render_in_the_plugin_process() {
        // 进程内插件由宿主自己建视图；进程外插件的窗口归它自己的进程。
        assert!(!PluginKind::BuiltInRust.renders_in_plugin_process());
        assert!(!PluginKind::ExtRust.renders_in_plugin_process());
        assert!(PluginKind::SubProcess.renders_in_plugin_process());
        assert!(PluginKind::ExtProcess.renders_in_plugin_process());
    }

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
            startup: PluginStartup::default(),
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

    /// 不写 `startup` 的旧 manifest 照常解析，默认惰性启动。
    #[test]
    fn manifest_without_startup_field_parses_as_lazy() {
        let value = serde_json::to_value(sample()).unwrap();
        let mut object = value.as_object().unwrap().clone();
        object.remove("startup");
        let back: PluginManifest =
            serde_json::from_value(serde_json::Value::Object(object)).unwrap();
        assert_eq!(back.startup, PluginStartup::Lazy);
        assert_eq!(PluginStartup::default(), PluginStartup::Lazy);
    }

    /// 声明 eager 的插件能被读出来；枚举只有两档，序列化就是变体名。
    #[test]
    fn startup_declaration_round_trips() {
        let mut manifest = sample();
        manifest.startup = PluginStartup::Eager;
        let json = serde_json::to_string(&manifest).unwrap();
        assert!(json.contains("\"startup\":\"Eager\""), "{json}");
        let back: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.startup, PluginStartup::Eager);
    }

    #[test]
    fn manifest_round_trips() {
        let m = sample();
        let json = serde_json::to_string(&m).unwrap();
        let back: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(m, back);
    }

    /// 三个变体都把「参考点 + 宽高」放在同样的两个槽位，读取函数不因变体而异。
    #[test]
    fn surface_position_exposes_size_and_reference() {
        let sized = SurfacePosition::sized(640.0, 420.0);
        assert_eq!(
            sized.size().map(|s| (s.width, s.height)),
            Some((640.0, 420.0))
        );
        assert_eq!(sized.cursor_offset(), None);
        assert_eq!(sized.monitor_origin(), None);

        let at_cursor = SurfacePosition::Cursor(Some((12.0, 8.0)), Some((520.0, 300.0)));
        assert_eq!(at_cursor.cursor_offset(), Some((12.0, 8.0)));
        assert_eq!(at_cursor.monitor_origin(), None);
        assert_eq!(at_cursor.size().map(|s| s.height), Some(300.0));

        let on_primary = SurfacePosition::PrimaryMonitor(Some((0.0, 0.0)), None);
        assert_eq!(on_primary.monitor_origin(), Some((0.0, 0.0)));
        assert_eq!(on_primary.cursor_offset(), None);
        assert!(on_primary.size().is_none(), "未声明尺寸时应沿用宿主默认值");
    }

    /// 省略尺寸不等于 0：宿主必须能区分「没声明」与「声明成 0 后被夹到下限」。
    #[test]
    fn surface_position_round_trips_through_serde() {
        let declared = SurfacePosition::Cursor(Some((5.0, 6.0)), Some((700.0, 500.0)));
        let json = serde_json::to_string(&declared).unwrap();
        assert_eq!(
            serde_json::from_str::<SurfacePosition>(&json).unwrap(),
            declared
        );

        let omitted = SurfacePosition::CursorMonitor(None, None);
        let json = serde_json::to_string(&omitted).unwrap();
        assert_eq!(
            serde_json::from_str::<SurfacePosition>(&json).unwrap(),
            omitted
        );
    }
}
