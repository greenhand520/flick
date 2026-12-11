//! 关于页。
use crate::home::view::HomeWindowView;
use crate::home::page::{HOME_ABOUT_ROW_HEIGHT, overview_counters};
use flick_plugin_ui_gpui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;
use crate::theme;

impl HomeWindowView {
    pub(crate) fn render_home_about(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let (plugins, actions, _) = overview_counters(snapshot);
        let rows = [
            ("应用", flick_domain::APP_ID.to_string()),
            ("版本", env!("CARGO_PKG_VERSION").to_string()),
            (
                "构建",
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
                .to_string(),
            ),
            ("插件数", plugins.to_string()),
            ("动作数", actions.to_string()),
        ];
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for (label, value) in rows {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(label)
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(value)
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        for (name, path) in &snapshot.paths {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(name.clone())
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(path.clone())
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        column.into_any_element()
    }
}
