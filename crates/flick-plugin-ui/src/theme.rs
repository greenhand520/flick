//! 主题的**取值**（纯数据，不依赖 gpui）。
//!
//! 这里只回答「暗/亮取哪一套、圆角各是多少」；把它换算成 gpui 的 `Hsla`、
//! 写进 gpui-kit 的组件主题，是 `flick-plugin-ui-gpui::theme` 的事。

use crate::Metrics;

pub use crate::metrics::{BUTTON_RADIUS, CARD_RADIUS, PANEL_WIDTH};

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

/// 面板渲染使用的语义色板 = 领域层 [`flick_domain::theme::ThemePalette`]。
pub type UiTheme = flick_domain::theme::ThemePalette;

/// 从完整主题快照解析 UI 调色板与尺寸。
pub fn resolve(snapshot: &flick_domain::theme::ThemeSnapshot) -> (UiTheme, Metrics) {
    let mut metrics = Metrics::default();
    metrics.radius_panel = snapshot.pack.radii.panel;
    metrics.radius_row = snapshot.pack.radii.result;
    metrics.radius_card = snapshot.pack.radii.card;
    metrics.radius_button = snapshot.pack.radii.button;
    metrics.radius_input = snapshot.pack.radii.input;
    metrics.radius_result = snapshot.pack.radii.result;
    (snapshot.palette(), metrics)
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
        use flick_domain::theme::ThemeColor;
        assert_eq!(dark_ui.panel_bg, ThemeColor::rgb(28, 28, 31));
        assert_eq!(dark_ui.surface, ThemeColor::rgb(46, 46, 50));
        assert_eq!(dark_ui.search_box_bg, ThemeColor::rgb(28, 28, 31));
        assert_eq!(dark_ui.search_box_border, ThemeColor::rgb(46, 46, 50));
        assert_eq!(dark_ui.input_bg, ThemeColor::rgb(28, 28, 31));
        assert_eq!(dark_ui.input_border, ThemeColor::rgb(28, 28, 31));
        assert_eq!(dark_ui.result_bg, ThemeColor::rgb(46, 46, 50));
        assert_eq!(dark_ui.result_border, ThemeColor::rgb(46, 46, 50));
        assert_eq!(dark_ui.border, ThemeColor::rgb(46, 46, 50));
        assert_eq!(dark_ui.nav_selected, ThemeColor::rgb(46, 46, 50));
        assert_eq!(light_ui.panel_bg, ThemeColor::rgb(250, 250, 252));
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
                assert!(color.a > 0, "{mode:?} chart color {index} is transparent");
                for other in colors.iter().skip(index + 1) {
                    assert_ne!(color, other, "{mode:?} chart colors {index} collide");
                }
            }
        }
    }
}
