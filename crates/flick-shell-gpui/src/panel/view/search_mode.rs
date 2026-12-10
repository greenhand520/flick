//! 搜索模式：面板未打开 Surface 时的内容区渲染。
//!
//! 共用部分（overlay 根、卡片、输入行、附件 chip）由 `view.rs` 渲染，本文件负责
//! 搜索行以下的三选一内容：
//!
//! 1. 「最近使用」小节（无结果、无 Surface 且开关打开时）；
//! 2. 搜索结果小节（Grid / List 两种视图）与动作回显行；
//! 3. 「正在执行…」延迟占位行（慢调用超过阈值才显示）。
//!
//! 这三者互斥，优先级为：占位行 > 结果区 > 最近使用。

use super::{PanelLayout, PanelView};
use crate::panel::layout::recent_section_visible;
use crate::panel::search_layout::{SECTION_GAP, build_result_sections};
use crate::panel::widgets::should_show_running_row;
use crate::theme;
use crate::theme::Metrics;
use flick_domain::{ActionOutcome, SearchResultView};
use flick_ui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;

impl PanelView {
    /// 在已搭好的卡片上追加搜索模式内容区，返回完整面板。
    pub(crate) fn render_search_mode(
        &mut self,
        layout: &PanelLayout,
        ui: &theme::UiTheme,
        mut panel: gpui_kit::Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        // 「最近使用」一节：无活动 Surface、且当前没有搜索结果时才渲染。
        if recent_section_visible(
            &self.app_state.panel,
            self.app_state.show_recent,
            &self.app_state.recent,
        ) && let Some(row) = self.render_recent_row(ui, cx)
        {
            panel = panel.child(row);
        }

        let has_results =
            !self.app_state.panel.routes.is_empty() || self.app_state.panel.last_outcome.is_some();
        // 优先级：延迟占位行 > 结果区。两者都为空时只留输入区（最近使用已在上方）。
        if self.running_row_armed && should_show_running_row(self.app_state.panel.active_invocation)
        {
            panel = panel.child(self.render_running_row(ui));
        } else if has_results {
            let metrics = self.metrics;
            panel = panel.child(self.render_results(layout, ui, &metrics, cx));
        }
        panel
    }

    /// 「正在执行…」占位行：慢调用超过阈值才解锁显示（见 `track_running_row`）。
    fn render_running_row(&self, ui: &theme::UiTheme) -> AnyElement {
        div()
            .w_full()
            .px_3()
            .py_2()
            .text_color(col(ui.text_muted))
            .child(Label::new("正在执行…"))
            .into_any_element()
    }

    /// 结果区：可滚动的结果小节列表 + 兜底回显行（Surface 徽标或动作结果）。
    fn render_results(
        &mut self,
        layout: &PanelLayout,
        ui: &theme::UiTheme,
        metrics: &Metrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let results_max = (layout.search_max - metrics.input_height).max(0.0);
        let mut results = div()
            .id("flick-results")
            .flex()
            .flex_col()
            .gap(px(SECTION_GAP))
            .w_full()
            .max_h(px(results_max))
            .overflow_y_scroll()
            .pt(px(metrics.content_gap))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );

        let sections = build_result_sections(&self.app_state.panel.routes);
        for section in &sections {
            let block = match section.view {
                SearchResultView::Grid => self.render_result_grid(section, ui, cx),
                SearchResultView::List => self.render_result_list(section, ui, cx),
            };
            results = results.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(SECTION_GAP))
                    .child(self.render_section_header(&section.title, ui))
                    .child(block),
            );
        }

        if let Some(row) = self.render_outcome_row(ui, metrics) {
            results = results.child(row);
        }
        results.into_any_element()
    }

    /// 兜底回显行：已打开但 body 为空时输出 Surface 徽标，否则输出最后一次动作结果。
    ///
    /// 打开 Surface 但 body 为空时不再输出 "Surface: {id}" 纯文本；
    /// 按 spec §4.4 用 Badge("Surface") + Text(title 或 surface_id) 组合渲染。
    fn render_outcome_row(&self, ui: &theme::UiTheme, metrics: &Metrics) -> Option<AnyElement> {
        let row = || {
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded(px(metrics.radius_row))
                .bg(col(ui.surface))
                .text_color(col(ui.text_muted))
        };
        if let Some(open) = self.app_state.panel.opened_surface() {
            let label = open.surface_id.clone();
            return Some(
                row()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .rounded_full()
                            .px_2()
                            .py_1()
                            .bg(col(ui.text_muted))
                            .text_color(col(ui.panel_bg))
                            .child(Label::new("Surface")),
                    )
                    .child(div().child(Label::new(label)))
                    .into_any_element(),
            );
        }
        let text = outcome_text(self.app_state.panel.last_outcome.as_ref()?)?;
        Some(row().child(Label::new(text)).into_any_element())
    }
}

/// 把动作结果映射为面板内回显的一行文字；`Notice` 由宿主发系统通知，面板里不再占一行。
fn outcome_text(outcome: &ActionOutcome) -> Option<String> {
    match outcome {
        ActionOutcome::Data(value) => Some(format!("Result: {value}")),
        ActionOutcome::Notice { .. } => None,
        ActionOutcome::Error(error) => Some(format!("Error: {error}")),
        ActionOutcome::Text(text) => Some(text.clone()),
        ActionOutcome::Url(url) => Some(url.clone()),
        ActionOutcome::File(file) => Some(file.display_name.clone()),
        ActionOutcome::OpenSurface { .. } => {
            unreachable!("OpenSurface 已由 opened_surface 分支处理")
        }
        ActionOutcome::NeedsInput { placeholder, .. } => Some(format!("需要输入：{placeholder}")),
    }
}
