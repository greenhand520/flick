use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::Sizable;
use gpui_kit::*;
use flick_plugin_ui_gpui::col;
use super::HomeEvent;
use super::view::HomeWindowView;
use crate::theme::{self, BUTTON_RADIUS};
use crate::view::title_bar::{TitleBar, TitleBarActions};
use crate::window_controls;

impl HomeWindowView {
    pub(crate) fn render_home_window_root(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<HomeWindowView>,
    ) -> AnyElement {
        // 标题栏：默认文字图标 + 「主页」 + 窗口控制；搜索入口暂时隐藏。
        let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
        // 关闭交给泵销毁窗口；最小化/最大化沿用 gpui 默认行为。
        let actions = TitleBarActions::new(|this: &mut Self, _: &mut Window, _: &mut Context<Self>| {
            let _ = this.home_close_tx.send(());
        });
        let title_bar = TitleBar::new("flick-home-titlebar", crate::detached::DETACHED_TITLEBAR_HEIGHT)
            .title("主页")
            .render(window, actions, icon_set, ui, &self.metrics, cx);

        let root = div()
            .id("flick-home-window-root")
            .w_full()
            .h_full()
            .bg(col(ui.panel_bg))
            .text_color(col(ui.text))
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .key_context("FlickHomeWindow")
            .on_action(cx.listener(Self::on_close_home))
            .child(title_bar);

        // 内容区：标题栏下方，保留原有内边距与间距。
        let mut content = div()
            .id("flick-home-content-wrap")
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            // .p(px(HOME_PADDING))
            .pt(px(0.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        // 快照失败横幅：错误未清除前始终可见。
        if let Some(error) = &self.state.error {
            content = content.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(self.metrics.radius_card))
                    .bg(col(ui.surface))
                    .child(
                        Label::new(error.clone())
                            .text_size(px(12.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }

        // 一次性通知 + 关闭按钮。
        if let Some(notice) = &self.state.notice {
            let text = notice.clone();
            content = content.child(
                div()
                    .id("flick-home-notice")
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(self.metrics.radius_card))
                    .bg(col(ui.surface))
                    .child(
                        Label::new(text)
                            .text_size(px(12.0))
                            .text_color(col(ui.text_muted))
                            .flex_grow(1.0),
                    )
                    .child(
                        Button::new("flick-home-notice-dismiss")
                            .outline()
                            .rounded(px(BUTTON_RADIUS))
                            .label("关闭")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch_home(HomeEvent::DismissNotice, window, cx);
                            })),
                    ),
            );
        }

        // 补参输入行：动作声明需要额外输入时，在六页内容上方收集。
        if self.state.pending_input.is_some() {
            content = content.child(self.render_needs_input(window, ui, cx));
        }

        content = content.child(self.render_home(window, ui, cx));
        root.child(content).into_any_element()
    }


    pub(crate) fn render_needs_input(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<HomeWindowView>,
    ) -> AnyElement {
        let Some(prompt) = self.state.pending_input.clone() else {
            return div().into_any_element();
        };
        let needs_input = self.needs_input.clone();
        // 占位文字跟随动作声明；只在变化时写入控件。
        needs_input.update(cx, |state, cx| {
            state.set_placeholder(prompt.placeholder.clone(), window, cx);
        });
        div()
            .id("flick-home-needs-input")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(self.metrics.radius_card))
            .bg(col(ui.surface))
            .border_1()
            .border_color(col(ui.border))
            .p(px(10.0))
            .child(
                Label::new(prompt.label)
                    .text_size(px(13.0))
                    .text_color(col(ui.text)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .child(
                        Input::new(&needs_input)
                            .w_full()
                            .with_size(component::Size::Large),
                    )
                    .child(
                        Button::new("flick-home-needs-input-submit")
                            .primary()
                            .rounded(px(BUTTON_RADIUS))
                            .label("提交")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let text = this.needs_input.read(cx).value().to_string();
                                this.dispatch_home(HomeEvent::SubmitNeedsInput { text }, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

}
