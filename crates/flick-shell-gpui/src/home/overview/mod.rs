//! 概览页（最近使用 / 统计 / 磁盘占用条形图 / 备份入口）。
use crate::home::view::HomeWindowView;
use crate::home::page::{HOME_BAR_ROW_HEIGHT, HOME_CHART_HEIGHT, HOME_ROW_HEIGHT, bar_segments, format_size, overview_counters, relative_time};
use crate::home::{HomeEvent};
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::{Context, *};
use crate::theme::{self, BUTTON_RADIUS};
use crate::home::widgets::{home_card, legend, stat_card};
use flick_plugin_ui_gpui::col;


impl HomeWindowView {

    pub(crate) fn render_home_overview(
        &self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let mut column = div().flex().flex_col().gap(px(12.0)).w_full();

        // 统计卡片
        let (plugins, actions, surfaces) = overview_counters(snapshot);
        column = column.child(
            div()
                .w_full()
                .flex()
                .gap(px(self.metrics.row_gap))
                .child(stat_card("插件", plugins, ui))
                .child(stat_card("动作", actions, ui))
                .child(stat_card("页面", surfaces, ui)),
        );

        // 最近使用
        let mut recent = div().flex().flex_col().gap(px(2.0)).w_full();
        recent = recent.child(Label::new("最近使用").text_color(col(ui.text_muted)));
        if snapshot.recent.is_empty() {
            recent = recent.child(Label::new("还没有使用记录").text_color(col(ui.text_muted)));
        } else {
            let now = flick_domain::now_secs();
            for entry in snapshot.recent.iter().take(8) {
                let action_id = entry.action_id.clone();
                let item_id = entry.item_id.clone();
                let handle = entry.handle.clone();
                let title = entry.title.clone();
                recent = recent.child(
                    div()
                        .id(format!("flick-recent-{}", entry.action_id))
                        .h(px(HOME_ROW_HEIGHT))
                        .w_full()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(BUTTON_RADIUS))
                        .cursor_pointer()
                        .hover(|style| style.bg(col(ui.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                // 主页条目直接执行：独立的 `InvokeAction` 通道
                                // （不参与候选身份校验，因为主页条目没有查询代次）。
                                this.dispatch_home(
                                    HomeEvent::InvokeAction {
                                        action_id: action_id.clone(),
                                        item_id: item_id.clone(),
                                        handle: handle.clone(),
                                        title: Some(title.clone()),
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                        .child(
                            Label::new(entry.plugin_id.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        )
                        .child(
                            Label::new(relative_time(entry.used_at_secs, now))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        column = column.child(home_card(ui).child(recent));

        // 磁盘条形图
        column = column.child(home_card(ui).child(self.render_home_chart(ui)));

        // 备份/恢复入口
        column = column.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    Button::new("flick-home-backup")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("备份")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.notice = Some("备份功能即将支持".to_string());
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("flick-home-restore")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("恢复")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.notice = Some("恢复功能即将支持".to_string());
                            cx.notify();
                        })),
                ),
        );

        if let Some(notice) = &self.state.notice {
            column = column.child(
                Label::new(notice.clone())
                    .text_size(px(12.0))
                    .text_color(col(ui.text_muted)),
            );
        }

        column.into_any_element()
    }


    pub(crate) fn render_home_chart(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let max_total = snapshot
            .plugins
            .iter()
            .map(|plugin| plugin.size.total())
            .max()
            .unwrap_or(0);
        let mut chart = div()
            .id("flick-home-chart")
            .w_full()
            .h(px(HOME_CHART_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0));
        if max_total == 0 {
            chart = chart.child(Label::new("暂无占用数据").text_color(col(ui.text_muted)));
            return chart.into_any_element();
        }
        for plugin in &snapshot.plugins {
            let mut bar = div()
                .flex()
                .h(px(14.0))
                .w_full()
                .rounded(px(4.0))
                .overflow_hidden();
            for (index, ratio) in bar_segments(&plugin.size, max_total) {
                let color = match index {
                    0 => ui.chart_data,
                    1 => ui.chart_cache,
                    2 => ui.chart_tmp,
                    _ => ui.chart_body,
                };
                bar = bar.child(
                    div()
                        .h_full()
                        // `relative(f32)` 来自 gpui 的 geometry 模块（`use gpui_kit::{Context, *};` 已带入）。
                        .flex_basis(relative(ratio))
                        .bg(col(color)),
                );
            }
            chart = chart.child(
                div()
                    .h(px(HOME_BAR_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .child(Label::new(plugin.name.clone()).text_size(px(12.0))),
                    )
                    .child(div().flex_1().child(bar))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(format_size(plugin.size.total()))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    ),
            );
        }
        // 图例
        chart = chart.child(
            div()
                .flex()
                .gap(px(10.0))
                .pt(px(6.0))
                .child(legend(ui.chart_data, "数据", ui))
                .child(legend(ui.chart_cache, "缓存", ui))
                .child(legend(ui.chart_tmp, "临时", ui))
                .child(legend(ui.chart_body, "本体", ui)),
        );
        chart.into_any_element()
    }


}
