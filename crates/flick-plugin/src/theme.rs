//! 主题包领域类型：颜色、调色板、圆角、主题快照与内置 `gnome` 主题。

use serde::{Deserialize, Serialize};

use crate::style::ThemeMode;

/// 一个 RGBA 颜色，`a` 为 0-255 alpha。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ThemeColor {
    /// 红色通道。
    pub r: u8,
    /// 绿色通道。
    pub g: u8,
    /// 蓝色通道。
    pub b: u8,
    /// 透明度通道。
    pub a: u8,
}

impl ThemeColor {
    /// 构造不透明颜色。
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// 构造带 alpha 的颜色。
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 解析 `#RRGGBB` 或 `#RRGGBBAA`（`#` 可省略）。
    pub fn parse(input: &str) -> Result<Self, String> {
        let text = input.trim();
        let hex = text.strip_prefix('#').unwrap_or(text);
        if hex.len() != 6 && hex.len() != 8 {
            return Err(format!("invalid theme color length: {text}"));
        }
        let mut channels = [255u8; 4];
        for (index, channel) in channels.iter_mut().enumerate().take(hex.len() / 2) {
            let start = index * 2;
            *channel = u8::from_str_radix(&hex[start..start + 2], 16)
                .map_err(|error| format!("invalid theme color {text}: {error}"))?;
        }
        Ok(Self {
            r: channels[0],
            g: channels[1],
            b: channels[2],
            a: channels[3],
        })
    }

    /// 序列化为 `#RRGGBB` 或 `#RRGGBBAA`。
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// 按 WCAG 相对亮度选择黑/白前景色。
    pub fn contrast_fg(self) -> Self {
        fn linear(channel: u8) -> f32 {
            let value = channel as f32 / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        let luminance = 0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b);
        if luminance > 0.5 {
            Self::rgb(0, 0, 0)
        } else {
            Self::rgb(255, 255, 255)
        }
    }
}

impl From<ThemeColor> for (u8, u8, u8, u8) {
    fn from(color: ThemeColor) -> Self {
        (color.r, color.g, color.b, color.a)
    }
}

impl From<ThemeColor> for String {
    fn from(color: ThemeColor) -> Self {
        color.to_hex()
    }
}

impl TryFrom<String> for ThemeColor {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

/// 一套主题的完整语义色板。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    /// 页面 / 面板背景。
    pub panel_bg: ThemeColor,
    /// 卡片与插件绘制区背景。
    pub surface: ThemeColor,
    /// 搜索框（面板外壳）背景。
    #[serde(default = "default_search_box_bg")]
    pub search_box_bg: ThemeColor,
    /// 搜索框（面板外壳）边框。
    #[serde(default = "default_search_box_border")]
    pub search_box_border: ThemeColor,
    /// 搜索输入框背景。
    #[serde(default = "default_input_bg")]
    pub input_bg: ThemeColor,
    /// 搜索输入框边框。
    #[serde(default = "default_input_border")]
    pub input_border: ThemeColor,
    /// 搜索结果矩形背景。
    #[serde(default = "default_result_bg")]
    pub result_bg: ThemeColor,
    /// 搜索结果矩形边框。
    #[serde(default = "default_result_border")]
    pub result_border: ThemeColor,
    /// 主文字。
    pub text: ThemeColor,
    /// 次要文字。
    pub text_muted: ThemeColor,
    /// 选中项背景。
    pub selected_bg: ThemeColor,
    /// 选中项文字。
    pub selected_fg: ThemeColor,
    /// 悬停背景。
    pub hover_bg: ThemeColor,
    /// 边框。
    pub border: ThemeColor,
    /// 阴影。
    pub shadow: ThemeColor,
    /// 主页导航选中背景。
    pub nav_selected: ThemeColor,
    /// 强调色。
    pub accent: ThemeColor,
    /// 强调色上的文字。
    pub accent_fg: ThemeColor,
    /// 危险色。
    pub danger: ThemeColor,
    /// 成功色。
    pub success: ThemeColor,
    /// 警告色。
    pub warning: ThemeColor,
    /// 图表数据段。
    pub chart_data: ThemeColor,
    /// 图表缓存段。
    pub chart_cache: ThemeColor,
    /// 图表临时文件段。
    pub chart_tmp: ThemeColor,
    /// 图表插件本体段。
    pub chart_body: ThemeColor,
}

/// 旧主题文件缺少搜索框字段时的默认背景。
fn default_search_box_bg() -> ThemeColor {
    ThemeColor::rgb(28, 28, 31)
}

/// 旧主题文件缺少搜索框字段时的默认边框。
fn default_search_box_border() -> ThemeColor {
    ThemeColor::rgb(46, 46, 50)
}

/// 旧主题文件缺少输入框字段时的默认背景。
fn default_input_bg() -> ThemeColor {
    ThemeColor::rgb(46, 46, 50)
}

/// 旧主题文件缺少输入框字段时的默认边框。
fn default_input_border() -> ThemeColor {
    ThemeColor::rgb(46, 46, 50)
}

/// 旧主题文件缺少结果字段时的默认背景。
fn default_result_bg() -> ThemeColor {
    ThemeColor::rgb(46, 46, 50)
}

/// 旧主题文件缺少结果字段时的默认边框。
fn default_result_border() -> ThemeColor {
    ThemeColor::rgb(46, 46, 50)
}

/// 主题圆角 token。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ThemeRadii {
    /// 面板圆角。
    pub panel: f32,
    /// 卡片圆角。
    pub card: f32,
    /// 普通按钮圆角。
    pub button: f32,
    /// 输入框圆角。
    pub input: f32,
    /// 结果矩形圆角。
    pub result: f32,
}

impl Default for ThemeRadii {
    fn default() -> Self {
        Self {
            panel: 13.0,
            card: 13.0,
            button: 10.0,
            input: 13.0,
            result: 13.0,
        }
    }
}

/// 一个完整主题包，包含暗/亮两套色板与圆角。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemePack {
    /// 主题 id，等于文件名 stem；内置主题为 `gnome`。
    pub id: String,
    /// 主题展示名。
    pub name: String,
    /// 圆角 token。
    pub radii: ThemeRadii,
    /// 暗色调色板。
    pub dark: ThemePalette,
    /// 亮色调色板。
    pub light: ThemePalette,
}

impl ThemePack {
    /// 代码内置的 `gnome` 默认主题；用户文件不能覆盖。
    pub fn builtin_gnome() -> Self {
        Self {
            id: "gnome".to_string(),
            name: "GNOME".to_string(),
            radii: ThemeRadii::default(),
            dark: ThemePalette {
                panel_bg: ThemeColor::rgb(28, 28, 31),
                surface: ThemeColor::rgb(46, 46, 50),
                search_box_bg: ThemeColor::rgb(28, 28, 31),
                search_box_border: ThemeColor::rgb(46, 46, 50),
                input_bg: ThemeColor::rgb(28, 28, 31),
                input_border: ThemeColor::rgb(28, 28, 31),
                result_bg: ThemeColor::rgb(46, 46, 50),
                result_border: ThemeColor::rgb(46, 46, 50),
                text: ThemeColor::rgb(231, 234, 240),
                text_muted: ThemeColor::rgb(154, 163, 178),
                selected_bg: ThemeColor::rgba(208, 188, 255, 71),
                selected_fg: ThemeColor::rgb(234, 221, 255),
                hover_bg: ThemeColor::rgba(255, 255, 255, 20),
                border: ThemeColor::rgb(46, 46, 50),
                shadow: ThemeColor::rgba(0, 0, 0, 87),
                nav_selected: ThemeColor::rgb(46, 46, 50),
                accent: ThemeColor::rgb(53, 132, 228),
                accent_fg: ThemeColor::rgb(255, 255, 255),
                danger: ThemeColor::rgb(230, 45, 66),
                success: ThemeColor::rgb(52, 199, 123),
                warning: ThemeColor::rgb(245, 181, 68),
                chart_data: ThemeColor::rgb(53, 132, 228),
                chart_cache: ThemeColor::rgb(63, 185, 80),
                chart_tmp: ThemeColor::rgb(210, 153, 34),
                chart_body: ThemeColor::rgb(139, 92, 246),
            },
            light: ThemePalette {
                panel_bg: ThemeColor::rgb(250, 250, 252),
                surface: ThemeColor::rgb(255, 255, 255),
                search_box_bg: ThemeColor::rgb(250, 250, 252),
                search_box_border: ThemeColor::rgb(226, 231, 239),
                input_bg: ThemeColor::rgb(250, 250, 252),
                input_border: ThemeColor::rgb(250, 250, 252),
                result_bg: ThemeColor::rgb(255, 255, 255),
                result_border: ThemeColor::rgb(226, 231, 239),
                text: ThemeColor::rgb(30, 35, 48),
                text_muted: ThemeColor::rgb(107, 114, 128),
                selected_bg: ThemeColor::rgba(103, 80, 164, 41),
                selected_fg: ThemeColor::rgb(33, 0, 93),
                hover_bg: ThemeColor::rgba(0, 0, 0, 13),
                border: ThemeColor::rgb(226, 231, 239),
                shadow: ThemeColor::rgba(0, 0, 0, 51),
                nav_selected: ThemeColor::rgb(255, 255, 255),
                accent: ThemeColor::rgb(53, 132, 228),
                accent_fg: ThemeColor::rgb(255, 255, 255),
                danger: ThemeColor::rgb(230, 45, 66),
                success: ThemeColor::rgb(34, 169, 94),
                warning: ThemeColor::rgb(217, 145, 20),
                chart_data: ThemeColor::rgb(47, 111, 224),
                chart_cache: ThemeColor::rgb(46, 158, 67),
                chart_tmp: ThemeColor::rgb(181, 123, 18),
                chart_body: ThemeColor::rgb(113, 69, 214),
            },
        }
    }

    /// 取指定明暗模式的色板。
    pub fn palette(&self, mode: ThemeMode) -> ThemePalette {
        match mode {
            ThemeMode::Dark => self.dark,
            ThemeMode::Light => self.light,
        }
    }
}

/// 强调色来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccentSource {
    /// 使用主题文件里的 accent。
    Theme,
    /// 使用 GNOME 系统强调色覆盖。
    Gnome,
}

/// 宿主当前正在使用的完整主题快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeSnapshot {
    /// 主题包。
    pub pack: ThemePack,
    /// 当前明暗模式。
    pub mode: ThemeMode,
    /// GNOME 强调色覆盖；`None` 表示使用主题文件 accent。
    pub accent_override: Option<ThemeColor>,
    /// 强调色来源。
    pub accent_source: AccentSource,
}

impl ThemeSnapshot {
    /// 用内置 `gnome` 主题构造快照。
    pub fn builtin(mode: ThemeMode) -> Self {
        Self {
            pack: ThemePack::builtin_gnome(),
            mode,
            accent_override: None,
            accent_source: AccentSource::Theme,
        }
    }

    /// 返回应用了强调色覆盖的色板。
    pub fn palette(&self) -> ThemePalette {
        let mut palette = self.pack.palette(self.mode);
        if let Some(accent) = self.accent_override {
            palette.accent = accent;
            palette.accent_fg = accent.contrast_fg();
        }
        palette
    }

    /// 切换明暗模式，保留主题包与强调色覆盖。
    pub fn toggled(&self) -> Self {
        let mut next = self.clone();
        next.mode = self.mode.toggled();
        next
    }
}

/// 设置页可选的主题项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeOption {
    /// 主题 id。
    pub id: String,
    /// 展示名。
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_color_roundtrips_hex() {
        assert_eq!(
            ThemeColor::parse("#1C1C1F").unwrap(),
            ThemeColor::rgb(28, 28, 31)
        );
        assert_eq!(
            ThemeColor::parse("#D0BCFF47").unwrap(),
            ThemeColor::rgba(208, 188, 255, 71)
        );
        assert_eq!(ThemeColor::rgb(28, 28, 31).to_hex(), "#1C1C1F");
        assert_eq!(ThemeColor::rgba(208, 188, 255, 71).to_hex(), "#D0BCFF47");
        assert!(ThemeColor::parse("#XYZXYZ").is_err());
        assert!(ThemeColor::parse("#12345").is_err());
    }

    #[test]
    fn builtin_gnome_has_nav_selected_equal_to_surface() {
        let pack = ThemePack::builtin_gnome();
        assert_eq!(pack.id, "gnome");
        assert_eq!(pack.dark.nav_selected, pack.dark.surface);
        assert_eq!(pack.light.nav_selected, pack.light.surface);
    }

    #[test]
    fn accent_override_recomputes_accent_fg() {
        let mut snapshot = ThemeSnapshot::builtin(ThemeMode::Dark);
        snapshot.accent_override = Some(ThemeColor::rgb(230, 45, 66));
        snapshot.accent_source = AccentSource::Gnome;
        let palette = snapshot.palette();
        assert_eq!(palette.accent, ThemeColor::rgb(230, 45, 66));
        assert_eq!(palette.accent_fg, ThemeColor::rgb(255, 255, 255));
        assert_eq!(snapshot.accent_source, AccentSource::Gnome);
    }

    #[test]
    fn snapshot_toggled_keeps_pack_and_override() {
        let mut snapshot = ThemeSnapshot::builtin(ThemeMode::Dark);
        snapshot.accent_override = Some(ThemeColor::rgb(53, 132, 228));
        let toggled = snapshot.toggled();
        assert_eq!(toggled.mode, ThemeMode::Light);
        assert_eq!(toggled.accent_override, snapshot.accent_override);
        assert_eq!(toggled.pack.id, "gnome");
    }
}
