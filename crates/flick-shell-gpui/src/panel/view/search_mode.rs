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
//!
//! **搜索过之后**内容区之下多一条底栏：左格结果数、中格最近一次动作错误、
//! 右格快捷键（是否显示见 [`crate::panel::search_footer_visible`]）。底栏高度
//! 由布局（`panel::layout`）从内容上限里扣除，所以这里的滚动区必须同步让出
//! 同样的高度，否则最后一行会被底栏压住。

use super::{PanelLayout, PanelView};
use crate::panel::layout::recent_section_visible;
use crate::panel::search_layout::{SECTION_GAP, build_result_sections};
use crate::panel::widgets::should_show_running_row;
use crate::theme;
use crate::theme::Metrics;
use flick_application::presenter::PanelState;
use flick_domain::{ActionOutcome, SearchResultView};
use flick_plugin_ui_gpui::col;
use flick_plugin_protocol::footer::{FooterSlot, SurfaceFooter};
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
            &self.panel_state.panel,
            self.panel_state.show_recent,
            &self.panel_state.recent,
        ) && let Some(row) = self.render_recent_row(ui, cx)
        {
            panel = panel.child(row);
        }

        let has_results =
            !self.panel_state.panel.routes.is_empty() || self.panel_state.panel.last_outcome.is_some();
        // 优先级：延迟占位行 > 结果区。两者都为空时只留输入区（最近使用已在上方）。
        if self.running_row_armed && should_show_running_row(self.panel_state.panel.active_invocation)
        {
            panel = panel.child(self.render_running_row(ui));
        } else if has_results {
            panel = panel.child(self.render_results(layout, ui, cx));
        }
        // 底栏只在搜索过后出现：快捷键刚唤出、停在「最近使用」态时不占高度。
        if self.footer_visible() {
            let metrics = self.metrics_snapshot;
            if let Some(footer) = crate::view::footer::render_footer(
                &search_footer_content(&self.panel_state.panel),
                ui,
                &metrics,
            ) {
                // 结果区与底栏之间只留一份 `padding_bottom`（卡片底边内边距在
                // 有底栏时归零，见 `PanelView::panel_padding_bottom`），最后一行
                // 结果不压在分隔线上。
                //
                // 卡片多余的高度由上面那条弹簧吸收（见 `render`），不能让底栏变高
                // ——底栏必须严格是 `footer_height`，文字才能在整条里居中；也不能
                // 涨到这条间隔上，否则结果区与底栏之间会变成两倍留白。
                panel = panel
                    .child(div().w_full().flex_none().h(px(self.footer_gap())))
                    .child(footer);
            }
        }
        panel
    }

    /// 进行中占位行：慢调用超过阈值才解锁显示（见 `track_running_row`）。
    ///
    /// 插件推过增量就显示那条，否则退回笼统的「正在执行…」——用户在等的时候
    /// 总得知道等的是什么。
    fn render_running_row(&self, ui: &theme::UiTheme) -> AnyElement {
        let progress = self
            .panel_state
            .panel
            .progress
            .as_ref()
            .map(running_row_text)
            .unwrap_or_default();
        let label = if progress.is_empty() {
            "正在执行…".to_string()
        } else {
            progress
        };
        div()
            .w_full()
            .px_3()
            .py_2()
            .text_color(col(ui.text_muted))
            .child(Label::new(label))
            .into_any_element()
    }

    /// 结果区：可滚动的结果小节列表 + 兜底回显行（Surface 徽标或动作结果）。
    fn render_results(
        &mut self,
        layout: &PanelLayout,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let metrics = self.metrics_snapshot;
        // 结果区与底栏都在搜索框之下：两者共用 `search_max - 输入行` 的高度；
        // 底栏出现时结果区必须让出它，否则最后一行会被盖住。
        let footer_h = if self.footer_visible() {
            metrics.footer_height
        } else {
            0.0
        };
        let results_max = (layout.search_max - metrics.input_height - footer_h).max(0.0);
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

        let sections = build_result_sections(&self.panel_state.panel.routes);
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

        if let Some(row) = self.render_outcome_row(ui, &metrics) {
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
        if let Some(open) = self.panel_state.panel.opened_surface() {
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
        let text = outcome_text(self.panel_state.panel.last_outcome.as_ref()?)?;
        Some(row().child(Label::new(text)).into_any_element())
    }
}

/// 搜索模式底栏的三格内容：左=结果数，中=最近一次动作错误，右=快捷键帮助。
///
/// 中格只放 `Error`：其余结果（数据/文本/链接/文件）仍由结果区的回显行展示，
/// 错误移到中格后结果区不再重复渲染 `Error:` 那一行。
pub(crate) fn search_footer_content(panel: &PanelState) -> SurfaceFooter {
    let status = FooterSlot::info(format!("{} 个结果", panel.routes.len()));
    let message = match panel.last_outcome.as_ref() {
        Some(ActionOutcome::Error(error)) => Some(FooterSlot::error(error.to_string())),
        _ => None,
    };
    SurfaceFooter {
        status: Some(status),
        message,
        hint: Some(FooterSlot::info("回车 打开 · ↑↓ 选择 · esc 关闭")),
    }
}

/// 把动作结果映射为面板内回显的一行文字；`Notice` 由宿主发系统通知，面板里不再占一行。
fn outcome_text(outcome: &ActionOutcome) -> Option<String> {
    match outcome {
        ActionOutcome::Data(value) => Some(format!("Result: {value}")),
        ActionOutcome::Notice { .. } => None,
        // 错误改由底栏中格展示（红色），结果区不再重复一行。
        ActionOutcome::Error(_) => None,
        ActionOutcome::Text(text) => Some(text.clone()),
        ActionOutcome::Url(url) => Some(url.clone()),
        ActionOutcome::File(file) => Some(file.display_name.clone()),
        ActionOutcome::OpenSurface { .. } => {
            unreachable!("OpenSurface 已由 opened_surface 分支处理")
        }
        ActionOutcome::NeedsInput { placeholder, .. } => Some(format!("需要输入：{placeholder}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{outcome_text, search_footer_content};
    use flick_plugin_protocol::footer::FooterTone;
    use flick_domain::{ActionError, ActionOutcome, ActionId, RouteItem};

    fn panel_with_results(n: usize) -> flick_application::presenter::PanelState {
        let mut panel = crate::panel::tests::state().panel;
        panel.routes = (0..n)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        panel
    }

    #[test]
    fn footer_shows_result_count_in_status() {
        let footer = search_footer_content(&panel_with_results(3));
        assert_eq!(footer.status.unwrap().text, "3 个结果");
        assert!(footer.message.is_none());
        assert!(footer.hint.is_some());
    }

    #[test]
    fn footer_shows_error_in_message_slot() {
        let mut panel = panel_with_results(0);
        panel.last_outcome = Some(ActionOutcome::Error(ActionError::InvalidInput {
            message: "bad".into(),
        }));
        let footer = search_footer_content(&panel);
        assert_eq!(footer.status.unwrap().text, "0 个结果");
        let message = footer.message.unwrap();
        assert_eq!(message.tone, FooterTone::Error);
        assert!(message.text.contains("bad"), "{}", message.text);
    }

    #[test]
    fn non_error_outcome_keeps_message_empty() {
        let mut panel = panel_with_results(1);
        panel.last_outcome = Some(ActionOutcome::Text("copied".into()));
        assert!(search_footer_content(&panel).message.is_none());
    }

    /// 错误已经在中格显示，结果区不再重复 `Error:` 一行。
    #[test]
    fn error_outcome_no_longer_renders_a_row() {
        assert!(outcome_text(&ActionOutcome::Error(ActionError::DeadlineExceeded)).is_none());
    }
}

/// 一块增量在一行里怎么念。
///
/// `Item` 是成型的条目，一行放不下也不该硬塞——那属于结果区，这里只当没收到，
/// 继续显示上一条旁白。空串表示「没有可说的」。
fn running_row_text(update: &flick_domain::ActionUpdate) -> String {
    match update {
        flick_domain::ActionUpdate::Text(text) => text.clone(),
        flick_domain::ActionUpdate::Progress { fraction, label } => {
            match (label, fraction) {
                (Some(label), Some(fraction)) => format!("{label} {:.0}%", fraction * 100.0),
                (Some(label), None) => label.clone(),
                (None, Some(fraction)) => format!("正在执行… {:.0}%", fraction * 100.0),
                (None, None) => String::new(),
            }
        }
        flick_domain::ActionUpdate::Item(_) => String::new(),
    }
}
