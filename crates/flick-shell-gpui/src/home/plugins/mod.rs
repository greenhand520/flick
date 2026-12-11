//! 我的插件页。
use crate::home::view::HomeWindowView;
use crate::home::page::{HOME_ROW_HEIGHT, format_size};
use gpui_kit::component::label::Label;
use gpui_kit::*;
use crate::theme::{self};
use flick_plugin_ui_gpui::col;


impl HomeWindowView {
    pub(crate) fn render_home_plugins(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        if snapshot.plugins.is_empty() && snapshot.plugin_failures.is_empty() {
            return Label::new("还没有安装任何插件")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        if !snapshot.plugin_failures.is_empty() {
            column = column.child(
                Label::new(format!("注册失败（{}）", snapshot.plugin_failures.len()))
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted)),
            );
            for failure in &snapshot.plugin_failures {
                column = column.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .w_full()
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(Label::new(failure.name.clone()).text_color(col(ui.text)))
                                .child(
                                    Label::new(failure.plugin_id.clone())
                                        .text_size(px(11.0))
                                        .text_color(col(ui.text_muted)),
                                ),
                        )
                        .child(
                            Label::new(failure.summary.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        for plugin in &snapshot.plugins {
            column = column.child(
                div()
                    .h(px(HOME_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(plugin.name.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(format!("v{}", plugin.version))
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(plugin.author.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(format!(
                            "{} 动作 · {} 页面 · {}",
                            plugin.action_count,
                            plugin.surface_count,
                            format_size(plugin.size.total())
                        ))
                        .text_size(px(11.0))
                        .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }


}
