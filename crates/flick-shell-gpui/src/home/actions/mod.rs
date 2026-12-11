//! 所有功能页。
use crate::home::view::HomeWindowView;
use crate::home::page::HOME_ACTION_ROW_HEIGHT;
use gpui_kit::component::label::Label;
use gpui_kit::*;
use crate::theme::{self};
use flick_plugin_ui_gpui::col;


impl HomeWindowView {
    pub(crate) fn render_home_actions(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        if snapshot.actions.is_empty() {
            return Label::new("还没有注册任何动作")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for entry in &snapshot.actions {
            column = column.child(
                div()
                    .h(px(HOME_ACTION_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(entry.plugin_id.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }


}
