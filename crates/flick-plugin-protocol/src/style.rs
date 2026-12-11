//! Surface 样式（纯数据，不依赖 gpui）。

use serde::{Deserialize, Serialize};

/// 一套 Surface 呈现样式（颜色 + 尺寸）。
///
/// 可序列化：进程外插件要经线协议拿到同一份样式，颜色用 `(r,g,b,a)` 元组传递，
/// 与 `flick-ui` 当年的 `col()` 换算口径一致。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceStyle {
    /// 面板底色（Surface 根容器的背景，通常近不透明）。
    pub panel_bg: (u8, u8, u8, u8),
    /// 卡片/输入框等次级表面背景（半透明叠加在 `panel_bg` 之上）。
    pub surface: (u8, u8, u8, u8),
    /// 正文文字颜色。
    pub text: (u8, u8, u8, u8),
    /// 次要文字颜色（说明、占位、计数等弱化信息）。
    pub text_muted: (u8, u8, u8, u8),
    /// 描边/分隔线颜色。
    pub border: (u8, u8, u8, u8),
    /// 中性徽标颜色（无明确语义的标签）。
    pub badge_neutral: (u8, u8, u8, u8),
    /// 信息类徽标颜色（提示、说明）。
    pub badge_info: (u8, u8, u8, u8),
    /// 成功类徽标颜色（完成、可用）。
    pub badge_success: (u8, u8, u8, u8),
    /// 警告类徽标颜色（需注意但未失败）。
    pub badge_warning: (u8, u8, u8, u8),
    /// 危险类徽标颜色（错误、失败、破坏性操作）。
    pub badge_danger: (u8, u8, u8, u8),
    /// 主按钮背景（通常取主题 primary/selected 背景）。
    pub primary: (u8, u8, u8, u8),
    /// 主按钮前景（通常取主题 selected 前景）。
    pub primary_fg: (u8, u8, u8, u8),
    /// 主题强调色。
    pub accent: (u8, u8, u8, u8),
    /// 强调色文字。
    pub accent_fg: (u8, u8, u8, u8),
    /// 危险色。
    pub danger: (u8, u8, u8, u8),
    /// 成功色。
    pub success: (u8, u8, u8, u8),
    /// 警告色。
    pub warning: (u8, u8, u8, u8),
    /// 行圆角半径（卡片、按钮、行背景共用）。
    pub radius_row: f32,
    /// 卡片圆角。
    pub radius_card: f32,
    /// 按钮圆角。
    pub radius_button: f32,
    /// 输入框圆角。
    pub radius_input: f32,
    /// 结果矩形圆角。
    pub radius_result: f32,
    /// 块内水平内边距（卡片、代码块左右留白）。
    pub pad: f32,
    /// 行间距（同一分组内相邻行之间的垂直间隔）。
    pub row_gap: f32,
    /// 单行文字高度（代码块按行数估算高度时使用）。
    pub line_height: f32,
    /// 分组间距（不同 section 之间的垂直间隔）。
    pub section_gap: f32,
}

impl Default for SurfaceStyle {
    fn default() -> Self {
        Self {
            panel_bg: (20, 20, 24, 250),
            surface: (255, 255, 255, 10),
            text: (230, 225, 229, 255),
            text_muted: (154, 154, 160, 255),
            border: (255, 255, 255, 26),
            badge_neutral: (154, 154, 160, 255),
            badge_info: (120, 180, 255, 255),
            badge_success: (120, 200, 140, 255),
            badge_warning: (240, 190, 90, 255),
            badge_danger: (240, 120, 120, 255),
            primary: (103, 80, 164, 255),
            primary_fg: (255, 255, 255, 255),
            accent: (53, 132, 228, 255),
            accent_fg: (255, 255, 255, 255),
            danger: (230, 45, 66, 255),
            success: (52, 199, 123, 255),
            warning: (245, 181, 68, 255),
            radius_row: 13.0,
            radius_card: 13.0,
            radius_button: 10.0,
            radius_input: 13.0,
            radius_result: 13.0,
            pad: 10.0,
            row_gap: 8.0,
            line_height: 22.0,
            section_gap: 10.0,
        }
    }
}

impl SurfaceStyle {
    /// 从宿主主题快照生成插件可见的 Surface 样式。
    pub fn from_theme(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            panel_bg: color(palette.panel_bg),
            surface: color(palette.surface),
            text: color(palette.text),
            text_muted: color(palette.text_muted),
            border: color(palette.border),
            badge_neutral: color(palette.text_muted),
            badge_info: color(palette.accent),
            badge_success: color(palette.success),
            badge_warning: color(palette.warning),
            badge_danger: color(palette.danger),
            primary: color(palette.accent),
            primary_fg: color(palette.accent_fg),
            accent: color(palette.accent),
            accent_fg: color(palette.accent_fg),
            danger: color(palette.danger),
            success: color(palette.success),
            warning: color(palette.warning),
            radius_row: snapshot.pack.radii.result,
            radius_card: snapshot.pack.radii.card,
            radius_button: snapshot.pack.radii.button,
            radius_input: snapshot.pack.radii.input,
            radius_result: snapshot.pack.radii.result,
            ..Self::default()
        }
    }
}
