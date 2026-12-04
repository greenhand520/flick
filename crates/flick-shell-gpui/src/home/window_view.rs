//! 主页窗口根：自绘标题栏（「主页」+ 最小化/最大化/关闭）+ 错误/通知/补参。
use crate::home::view::HomeWindowView;
use crate::home::page::HOME_PADDING;
use crate::home::HomeEvent;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;
use crate::theme::{self, BUTTON_RADIUS};
use crate::window_controls::{self, WindowControlKind};
use flick_ui::render::col;

impl HomeWindowView {
    pub(crate) fn render_home_window_root(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<HomeWindowView>,
    ) -> AnyElement {
        // 标题栏：左侧「主页」，右侧窗口控制按钮；空白处拖动窗口。
        let mut titlebar = div()
            .id("flick-home-titlebar")
            .h(px(crate::detached::DETACHED_TITLEBAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.0))
            .pr(px(24.0))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());
        titlebar = titlebar.child(
            div()
                .id("flick-home-title")
                .h(px(crate::detached::DETACHED_TITLEBAR_HEIGHT))
                .flex()
                .items_center()
                .max_w(px(160.0))
                .pl(px(24.0))
                .flex_none()
                .truncate()
                .child(Label::new("主页").text_size(px(16.0))),
        );
        titlebar = titlebar.child(div().flex_1());
        let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
        let hovered_kind = self.control_hover;
        macro_rules! button {
            ($id:literal, $kind:expr, $fallback:expr) => {{
                let kind: WindowControlKind = $kind;
                let fallback: IconName = $fallback;
                let hovered = hovered_kind == Some(kind);
                // 关闭图标按文字字号 16px 设置；其余按钮沿用 20px。
                // let icon_size = if kind == WindowControlKind::Close { 16.0 } else { 20.0 };
                let icon_size = 24.0;
                let icon = match icon_set {
                    Some(set) => img(set.image(kind, hovered))
                        .w(px(icon_size))
                        .h(px(icon_size))
                        .into_any_element(),
                    None => Icon::new(fallback)
                        .with_size(gpui_kit::component::Size::Size(px(icon_size)))
                        .into_any_element(),
                };
                let base = div()
                    .id($id)
                    .w(px(icon_size))
                    .h(px(icon_size))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer();
                // 自定义 SVG 自带 hover 图案，只有 gpui 内置图标才叠加背景 hover。
                let base = if icon_set.is_some() {
                    base
                } else {
                    base.hover(|style| style.bg(col(ui.hover_bg)))
                };
                base.child(icon).on_hover(cx.listener(move |this, hovered, _, cx| {
                    this.set_control_hover(kind, *hovered, cx);
                }))
            }};
        }
        titlebar = titlebar
            .child(
                button!(
                    "flick-home-minimize",
                    WindowControlKind::Minimize,
                    IconName::WindowMinimize
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, window, cx| {
                        cx.stop_propagation();
                        window.minimize_window();
                    }),
                ),
            )
            .child(
                button!(
                    "flick-home-zoom",
                    WindowControlKind::Maximize,
                    IconName::WindowMaximize
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, window, cx| {
                        cx.stop_propagation();
                        window.zoom_window();
                    }),
                ),
            );
        titlebar = titlebar.child(
            button!(
                "flick-home-close",
                WindowControlKind::Close,
                IconName::WindowClose
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| {
                    cx.stop_propagation();
                    let _ = this.home_close_tx.send(());
                }),
            ),
        );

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
            .child(titlebar);

        // 内容区：标题栏下方，保留原有内边距与间距。
        let mut content = div()
            .id("flick-home-content-wrap")
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .p(px(HOME_PADDING))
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
                            .with_size(gpui_kit::component::Size::Large),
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
