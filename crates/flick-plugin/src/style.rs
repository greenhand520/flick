//! 主题与窗口控制的取值词汇。
//!
//! 这几个类型跨进程流动（宿主把主题推给插件进程），所以必须与契约同侧，
//! 而不能留在宿主内部的事件枚举里。

use serde::{Deserialize, Serialize};

/// 主题模式，取值与设置系统 `core.theme.mode` 一致。
///
/// 定义在协议层而不是某个外壳里：主题需要经 IPC 在宿主与 UI 之间同步
/// （`HostToUi::ThemeChanged` / `UiToHost::SetTheme`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    /// 暗色主题。
    Dark,
    /// 亮色主题。
    Light,
}

impl ThemeMode {
    /// 设置的序列化取值（`day`/`night` 以外的稳定字符串）。
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    /// 从设置字符串解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dark" => Some(ThemeMode::Dark),
            "light" => Some(ThemeMode::Light),
            _ => None,
        }
    }

    /// 返回相反的模式。
    pub fn toggled(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// 独立窗口右上角窗口控制按钮的图标风格。
///
/// 取值与设置系统 `core.theme.window_controls` 一致；`Auto` 由外壳按当前
/// 桌面环境解析，宿主与外壳之间只传该枚举，不传裸字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WindowControlStyle {
    /// 按当前桌面环境自动选择。
    #[default]
    Auto,
    /// gpui-kit 内置图标。
    Gpui,
    /// Adwaita 风格（GNOME 默认）。
    Adwaita,
    /// Breeze 风格（KDE 默认）。
    Breeze,
    /// Materia 风格。
    Materia,
    /// macOS 红黄绿圆点风格。
    OsxArc,
    /// Vimix 风格。
    Vimix,
    /// WhiteSur 风格。
    WhiteSur,
    /// Windwood 风格（Ubuntu 默认）。
    Windwood,
}

impl WindowControlStyle {
    /// 设置系统中的稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            WindowControlStyle::Auto => "auto",
            WindowControlStyle::Gpui => "gpui",
            WindowControlStyle::Adwaita => "adwaita",
            WindowControlStyle::Breeze => "breeze",
            WindowControlStyle::Materia => "materia",
            WindowControlStyle::OsxArc => "osx-arc",
            WindowControlStyle::Vimix => "vimix",
            WindowControlStyle::WhiteSur => "whitesur",
            WindowControlStyle::Windwood => "windwood",
        }
    }

    /// 从设置字符串解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(WindowControlStyle::Auto),
            "gpui" => Some(WindowControlStyle::Gpui),
            "adwaita" => Some(WindowControlStyle::Adwaita),
            "breeze" => Some(WindowControlStyle::Breeze),
            "materia" => Some(WindowControlStyle::Materia),
            "osx-arc" => Some(WindowControlStyle::OsxArc),
            "vimix" => Some(WindowControlStyle::Vimix),
            "whitesur" => Some(WindowControlStyle::WhiteSur),
            "windwood" => Some(WindowControlStyle::Windwood),
            _ => None,
        }
    }

    /// 设置页展示的合法枚举值列表。
    pub fn setting_variants() -> Vec<String> {
        [
            WindowControlStyle::Auto,
            WindowControlStyle::Gpui,
            WindowControlStyle::Adwaita,
            WindowControlStyle::Breeze,
            WindowControlStyle::Materia,
            WindowControlStyle::OsxArc,
            WindowControlStyle::Vimix,
            WindowControlStyle::WhiteSur,
            WindowControlStyle::Windwood,
        ]
        .into_iter()
        .map(|style| style.as_str().to_string())
        .collect()
    }
}
