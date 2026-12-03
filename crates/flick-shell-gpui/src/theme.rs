//! 主题与尺寸 token（纯数据，不依赖 gpui）。

/// 面板与独立 Surface 窗口共用的逻辑宽度（单一来源）。
///
/// `Metrics::default().width` 与 `detached::DETACHED_WIDTH`
/// 全部派生自这里，避免三处字面量各写一份 800.0 而漂移。
pub const PANEL_WIDTH: f32 = 800.0;

/// 卡片、插件绘制区与搜索框共用的圆角。
pub const CARD_RADIUS: f32 = 13.0;

/// 主页普通按钮（不含开关）的圆角。
pub const BUTTON_RADIUS: f32 = 10.0;

/// 暗/亮主题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl From<flick_domain::ThemeMode> for ThemeMode {
    fn from(mode: flick_domain::ThemeMode) -> Self {
        match mode {
            flick_domain::ThemeMode::Dark => ThemeMode::Dark,
            flick_domain::ThemeMode::Light => ThemeMode::Light,
        }
    }
}

impl From<ThemeMode> for flick_domain::ThemeMode {
    fn from(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => flick_domain::ThemeMode::Dark,
            ThemeMode::Light => flick_domain::ThemeMode::Light,
        }
    }
}

impl ThemeMode {
    /// 设置的序列化取值（与 `core.theme.mode` 一致）。
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    /// 返回相反的模式。
    pub fn toggled(self) -> ThemeMode {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// 面板尺寸（逻辑像素），来源见设计 §4.1。
///
/// 注意：这里全部是“面板卡片内部”的尺寸；面板距屏幕顶部的位置由
/// `lib.rs::PANEL_TOP_MARGIN` 控制，不在这里。
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    /// 面板总宽度；结果行、输入行都按这个宽度布局。
    pub width: f32,
    /// 搜索输入行的高度（只是这一行的高度，不是距屏幕顶部的距离）。
    /// 空态时整个面板高度就等于它。
    pub input_height: f32,
    /// 单条结果行的高度。
    pub row_height: f32,
    /// 相邻两条结果行之间的垂直间距。
    pub row_gap: f32,
    /// 整个面板卡片的最大高度（输入行 + 间距 + 结果区，再受此值钳制）。
    pub panel_max_height: f32,
    /// 面板卡片圆角；视觉上取窗口圆角（26）的一半，故为 13。
    pub radius_panel: f32,
    /// 单条结果行的圆角。
    pub radius_row: f32,
    /// 卡片圆角。
    pub radius_card: f32,
    /// 普通按钮圆角。
    pub radius_button: f32,
    /// 搜索输入框圆角。
    pub radius_input: f32,
    /// 结果矩形圆角。
    pub radius_result: f32,
    /// 面板左右内边距；控制内容（包括搜索图标）距离卡片左右边缘的距离。
    /// 放大镜到左边距离 = 此值 + `input_padding_h`（已覆盖 gpui 默认内边距）。
    pub padding_h: f32,
    /// 图标尺寸预留 token；当前查询行图标使用 gpui-kit 默认尺寸，尚未直接使用此值。
    pub icon_size: f32,
    /// 搜索行与下方结果区 / Surface 区之间的垂直间距。
    pub content_gap: f32,
    /// 搜索输入框自身（gpui Input）的左右内边距；用于覆盖 gpui 默认的 Large=12px，
    /// 在不改变字体大小的前提下把放大镜/文字拉近卡片边缘。
    pub input_padding_h: f32,
    /// 面板底部内边距；有结果 / Surface 时加在内容区下方，避免最后一行贴住卡片底边。
    pub padding_bottom: f32,
}

impl Metrics {
    /// 结果区 / Surface 区的最大高度。
    ///
    /// 由面板总高减去输入行、内容间距与底部内边距计算得到，保证结果区底部
    /// 不会被面板（`overflow_hidden`）裁掉。不再作为独立字段维护，避免两处
    /// 数值不同步。
    pub fn results_max_height(&self) -> f32 {
        (self.panel_max_height
            - self.input_height
            - self.content_gap
            - self.padding_bottom
            - self.padding_h)
            .max(0.0)
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            width: PANEL_WIDTH,
            input_height: 64.0,
            row_height: 56.0,
            row_gap: 12.0,
            panel_max_height: 600.0,
            // 与搜索框 / 卡片共用同一套 13px 圆角。
            radius_panel: CARD_RADIUS,
            radius_row: 13.0,
            radius_card: CARD_RADIUS,
            radius_button: BUTTON_RADIUS,
            radius_input: CARD_RADIUS,
            radius_result: CARD_RADIUS,
            padding_h: 12.0,
            icon_size: 24.0,
            content_gap: 8.0,
            input_padding_h: 4.0,
            padding_bottom: 12.0,
        }
    }
}

/// 一套主题调色板（RGBA，0-255）。
#[derive(Debug, Clone, Copy)]
pub struct UiTheme {
    /// 面板卡片主背景色；alpha 近 255 表示近不透明，不做真实背景模糊。
    pub panel_bg: (u8, u8, u8, u8),
    /// 结果行 / Surface 块的次要表面色。
    pub surface: (u8, u8, u8, u8),
    /// 搜索框（面板外壳）背景。
    pub search_box_bg: (u8, u8, u8, u8),
    /// 搜索框（面板外壳）边框。
    pub search_box_border: (u8, u8, u8, u8),
    /// 搜索输入框背景。
    pub input_bg: (u8, u8, u8, u8),
    /// 搜索输入框边框。
    pub input_border: (u8, u8, u8, u8),
    /// 搜索结果矩形背景。
    pub result_bg: (u8, u8, u8, u8),
    /// 搜索结果矩形边框。
    pub result_border: (u8, u8, u8, u8),
    /// 主要文字颜色（搜索词、结果标题）。
    pub text: (u8, u8, u8, u8),
    /// 次要文字颜色（占位、辅助信息）。
    pub text_muted: (u8, u8, u8, u8),
    /// 选中结果行的背景色。
    pub selected_bg: (u8, u8, u8, u8),
    /// 选中结果行的文字颜色。
    pub selected_fg: (u8, u8, u8, u8),
    /// 鼠标悬停时的背景色。
    pub hover_bg: (u8, u8, u8, u8),
    /// 边框颜色；当前面板不画 border，保留给后续样式使用。
    pub border: (u8, u8, u8, u8),
    /// 阴影颜色；当前面板不画 shadow，保留给后续样式使用。
    pub shadow: (u8, u8, u8, u8),
    /// 主页导航选中项背景色。
    pub nav_selected: (u8, u8, u8, u8),
    /// 主题强调色（主按钮、选中态）。
    pub accent: (u8, u8, u8, u8),
    /// 强调色上的文字颜色。
    pub accent_fg: (u8, u8, u8, u8),
    /// 危险色。
    pub danger: (u8, u8, u8, u8),
    /// 成功色。
    pub success: (u8, u8, u8, u8),
    /// 警告色。
    pub warning: (u8, u8, u8, u8),
    /// 条形图「数据」段颜色。
    pub chart_data: (u8, u8, u8, u8),
    /// 条形图「缓存」段颜色。
    pub chart_cache: (u8, u8, u8, u8),
    /// 条形图「临时」段颜色。
    pub chart_tmp: (u8, u8, u8, u8),
    /// 条形图「插件本体」段颜色。
    pub chart_body: (u8, u8, u8, u8),
}

/// 从完整主题快照解析 UI 调色板与尺寸。
pub fn resolve(snapshot: &flick_domain::theme::ThemeSnapshot) -> (UiTheme, Metrics) {
    let palette = snapshot.palette();
    let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
    let mut metrics = Metrics::default();
    metrics.radius_panel = snapshot.pack.radii.panel;
    metrics.radius_row = snapshot.pack.radii.result;
    metrics.radius_card = snapshot.pack.radii.card;
    metrics.radius_button = snapshot.pack.radii.button;
    metrics.radius_input = snapshot.pack.radii.input;
    metrics.radius_result = snapshot.pack.radii.result;
    let theme = UiTheme {
        panel_bg: color(palette.panel_bg),
        surface: color(palette.surface),
        search_box_bg: color(palette.search_box_bg),
        search_box_border: color(palette.search_box_border),
        input_bg: color(palette.input_bg),
        input_border: color(palette.input_border),
        result_bg: color(palette.result_bg),
        result_border: color(palette.result_border),
        text: color(palette.text),
        text_muted: color(palette.text_muted),
        selected_bg: color(palette.selected_bg),
        selected_fg: color(palette.selected_fg),
        hover_bg: color(palette.hover_bg),
        border: color(palette.border),
        shadow: color(palette.shadow),
        nav_selected: color(palette.nav_selected),
        accent: color(palette.accent),
        accent_fg: color(palette.accent_fg),
        danger: color(palette.danger),
        success: color(palette.success),
        warning: color(palette.warning),
        chart_data: color(palette.chart_data),
        chart_cache: color(palette.chart_cache),
        chart_tmp: color(palette.chart_tmp),
        chart_body: color(palette.chart_body),
    };
    (theme, metrics)
}

/// 把 8 位 RGBA 颜色转成 gpui 的 HSLA。
pub(crate) fn color_to_hsla((r, g, b, a): (u8, u8, u8, u8)) -> gpui_kit::Hsla {
    gpui_kit::Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
    .into()
}

/// 把主题快照同步到 gpui-kit 组件全局主题（含下拉 popover 背景）。
pub(crate) fn apply_component_theme(
    snapshot: &flick_domain::theme::ThemeSnapshot,
    window: Option<&mut gpui_kit::Window>,
    cx: &mut gpui_kit::App,
) {
    use gpui_kit::component::{Theme, ThemeMode as KitMode};
    let (ui, _) = resolve(snapshot);
    let mode = match snapshot.mode {
        flick_domain::ThemeMode::Dark => KitMode::Dark,
        flick_domain::ThemeMode::Light => KitMode::Light,
    };
    Theme::change(mode, window, cx);
    Theme::update(cx, |theme| {
        theme.window_radius = gpui_kit::px(26.0);
        theme.colors.window_border.a = 0.0;
        theme.colors.popover = color_to_hsla(ui.panel_bg);
        theme.colors.popover_foreground = color_to_hsla(ui.text);
        theme.colors.accent = color_to_hsla(ui.accent);
        theme.colors.accent_foreground = color_to_hsla(ui.accent_fg);
        theme.radius = gpui_kit::px(snapshot.pack.radii.button);
        theme.font_family = crate::ui_font_family().into();
        theme.mono_font_family = crate::ui_mono_font_family().into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::ThemeMode as DomainMode;

    fn snapshot(mode: DomainMode) -> flick_domain::theme::ThemeSnapshot {
        flick_domain::theme::ThemeSnapshot::builtin(mode)
    }

    #[test]
    fn dark_is_default_and_toggles() {
        assert_eq!(ThemeMode::Dark.toggled(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggled(), ThemeMode::Dark);
    }

    #[test]
    fn resolve_returns_snapshot_palette() {
        let dark = snapshot(DomainMode::Dark);
        let light = snapshot(DomainMode::Light);
        let (dark_ui, metrics) = resolve(&dark);
        let (light_ui, _) = resolve(&light);
        assert_eq!(dark_ui.panel_bg, (28, 28, 31, 255));
        assert_eq!(dark_ui.surface, (46, 46, 50, 255));
        assert_eq!(dark_ui.search_box_bg, (28, 28, 31, 255));
        assert_eq!(dark_ui.search_box_border, (46, 46, 50, 255));
        assert_eq!(dark_ui.input_bg, (46, 46, 50, 255));
        assert_eq!(dark_ui.input_border, (46, 46, 50, 255));
        assert_eq!(dark_ui.result_bg, (46, 46, 50, 255));
        assert_eq!(dark_ui.result_border, (46, 46, 50, 255));
        assert_eq!(dark_ui.border, (46, 46, 50, 255));
        assert_eq!(dark_ui.nav_selected, (46, 46, 50, 255));
        assert_eq!(light_ui.panel_bg, (250, 250, 252, 255));
        assert_eq!(metrics.radius_panel, 13.0);
        assert_eq!(metrics.radius_card, 13.0);
        assert_eq!(metrics.radius_button, 10.0);
        assert_eq!(metrics.radius_input, 13.0);
    }

    /// 图表四色必须深浅两套都给出，且互不相同（否则条形图分段不可辨）。
    #[test]
    fn chart_colors_are_distinct_in_both_modes() {
        for mode in [DomainMode::Dark, DomainMode::Light] {
            let (theme, _) = resolve(&snapshot(mode));
            let colors = [
                theme.chart_data,
                theme.chart_cache,
                theme.chart_tmp,
                theme.chart_body,
            ];
            for (index, color) in colors.iter().enumerate() {
                assert!(color.3 > 0, "{mode:?} chart color {index} is transparent");
                for other in colors.iter().skip(index + 1) {
                    assert_ne!(color, other, "{mode:?} chart colors {index} collide");
                }
            }
        }
    }
}
