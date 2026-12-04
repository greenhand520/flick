//! 主页布局骨架：左侧导航 + 内容分发到各页 *_view。
use crate::home::view::HomeWindowView;
use crate::home::page::{HOME_NAV_ROW_HEIGHT, HOME_NAV_WIDTH, HOME_PADDING};
use crate::home::HomeEvent;
use flick_domain::HomeTab;
use crate::home::page::HomeTabExt;
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::*;
use crate::theme::{self};
use crate::view::widgets::home_card;
use flick_ui::render::col;

impl HomeWindowView {
    pub(crate) fn render_home(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("flick-home")
            .w_full()
            .flex_1()
            // flex 子项默认 min-height:auto 会被内容撑高，导致主页高度超过面板
            // 且内部滚动区拿不到确定高度；归零后由面板固定高度约束滚动链。
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .gap(px(12.0))
            // 四边内边距保持一致：主页与面板顶部之间也留 16px。
            .p(px(HOME_PADDING))
            .child(self.render_home_nav(ui, cx))
            .child(self.render_home_content(window, ui, cx))
            .into_any_element()
    }


    pub(crate) fn render_home_nav(
        &self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut nav = div()
            .id("flick-home-nav")
            .w(px(HOME_NAV_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0));
        for (index, page) in HomeTab::all().into_iter().enumerate() {
            let selected = self.state.page == page;
            let (bg, fg) = if selected {
                (ui.nav_selected, ui.text)
            } else {
                (ui.panel_bg, ui.text)
            };
            let mut row = div()
                .id(("flick-home-nav-row", index))
                .h(px(HOME_NAV_ROW_HEIGHT))
                .w_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .rounded(px(self.metrics.radius_card))
                .cursor_pointer()
                .bg(col(bg))
                .text_color(col(fg))
                .child(Icon::new(page.icon()).with_size(gpui_kit::component::Size::Small))
                .child(Label::new(page.title()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch_home(HomeEvent::SelectPage(page), window, cx);
                        cx.stop_propagation();
                    }),
                );
            if !selected {
                row = row.hover(|style| style.bg(col(ui.hover_bg)));
            }
            nav = nav.child(row);
        }
        nav.into_any_element()
    }


    pub(crate) fn render_home_content(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pb(px(8.0))
            .child(
                Label::new(self.state.page.title())
                    .text_size(px(16.0))
                    .text_color(col(ui.text)),
            );

        let body: AnyElement = if let Some(error) = &self.state.error {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Label::new(error.clone()).text_color(col(ui.text_muted)))
                .into_any_element()
        } else if self.state.snapshot.is_none() {
            div()
                .child(Label::new("正在加载…").text_color(col(ui.text_muted)))
                .into_any_element()
        } else {
            match self.state.page {
                HomeTab::Overview => self.render_home_overview(ui, cx),
                HomeTab::Plugins => self.render_home_plugins(ui),
                HomeTab::Shortcuts => self.render_home_shortcuts(ui),
                HomeTab::Actions => self.render_home_actions(ui),
                HomeTab::Preferences => self.render_home_preferences(window, ui, cx),
                HomeTab::About => self.render_home_about(ui),
            }
        };

        // 概览页已经由多张卡片组成；其余页面统一放进一张内容卡片，
        // 与参考设计的卡片底色、边框和 13px 圆角保持一致。
        let body = if matches!(
            self.state.page,
            HomeTab::Overview | HomeTab::Preferences
        ) {
            // 概览页与偏好设置自己就是多卡片布局，不再套外层卡片。
            body
        } else {
            home_card(ui).child(body).into_any_element()
        };

        // `min_w(0)` 是关键：flex item 的 min-width 默认是 auto，内容固有宽度
        // （长设置说明、Enum 多 chip 行）会顶住父容器，让内容溢出面板右边界。
        div()
            .id("flick-home-content")
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("flick-home-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    // flex 子项默认 min-height:auto 会被内容撑高，导致插件设置
                    // 超出面板后无法滚动；显式归零后由 overflow_y_scroll 接管。
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }


}
