//! gpui 侧的主题落地层。
//!
//! 「暗/亮取哪套色、圆角多少」属于纯数据，住在
//! [`flick_plugin_ui::theme`]；这里只做两件 gpui 才能做的事：把领域颜色换算成
//! `Hsla`，以及把主题写进 gpui-kit 组件全局主题。

pub use flick_plugin_ui::theme::{
    BUTTON_RADIUS, CARD_RADIUS, PANEL_WIDTH, ThemeMode, UiTheme, resolve,
};
pub use flick_plugin_ui::Metrics;

/// 把 [`flick_domain::theme::ThemeColor`] 转成 gpui 的 HSLA。
pub fn color_to_hsla(color: impl Into<flick_domain::theme::ThemeColor>) -> gpui_kit::Hsla {
    let flick_domain::theme::ThemeColor { r, g, b, a } = color.into();
    gpui_kit::Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
    .into()
}

/// 把主题快照同步到 gpui-kit 组件全局主题（含下拉 popover 背景）。
pub fn apply_component_theme(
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
