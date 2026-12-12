use super::*;
use crate::panel::search_layout::{
    RECENT_SECTION_TITLE, ResultSection, SECTION_GAP, SECTION_HEADER_HEIGHT, grid_column_gap,
    grid_tile_size, recent_tile_size, tile_columns,
};

impl PanelView {
    pub(crate) fn result_icon(&self, item: &flick_domain::SearchResult) -> Option<ResultIcon> {
        match item.icon.as_ref()? {
            flick_domain::IconRef::Svg(text) => plugin_icon_bytes(text).map(ResultIcon::Svg),
            flick_domain::IconRef::Path(text) => {
                // 先按路径判断位图：位图不能读成字符串，也不能交给 SVG 渲染。
                if let Some(path) = resolve_icon_file_path(text)
                    && is_raster_image_path(&path)
                {
                    return Some(ResultIcon::Raster(path));
                }
                plugin_icon_bytes(text).map(ResultIcon::Svg)
            }
        }
    }

    pub(crate) fn render_result_icon(
        &self,
        item: &flick_domain::SearchResult,
        icon_size: f32,
        ui: &theme::UiTheme,
    ) -> AnyElement {
        match self.result_icon(item) {
            Some(ResultIcon::Svg(bytes)) => render_svg_image(&bytes, icon_size),
            Some(ResultIcon::Raster(path)) => render_raster_image(&path, icon_size),
            None => div()
                .w(px(icon_size))
                .h(px(icon_size))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Label::new(
                        item.title
                            .chars()
                            .next()
                            .map(String::from)
                            .unwrap_or_default(),
                    )
                    .text_size(px(16.0))
                    .text_color(col(ui.text_muted)),
                )
                .into_any_element(),
        }
    }

    /// 结果小节标题行（11px 弱化文字）。
    pub(crate) fn render_section_header(&self, title: &str, ui: &theme::UiTheme) -> AnyElement {
        div()
            .w_full()
            .h(px(SECTION_HEADER_HEIGHT))
            .flex()
            .items_center()
            .child(
                Label::new(title.to_string())
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted)),
            )
            .into_any_element()
    }

    pub(crate) fn render_result_grid(
        &self,
        section: &ResultSection,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor = section.positions.first().copied().unwrap_or(0);
        let columns = tile_columns(&self.metrics_snapshot);
        let column_gap = grid_column_gap(&self.metrics_snapshot, columns);
        let tile_size = grid_tile_size(&self.metrics_snapshot, columns);
        let entries: Vec<_> = section
            .items
            .iter()
            .zip(section.positions.iter().copied())
            .collect();
        // 面板本身已有 `padding_h` 左右内边距，这里不能再加，否则最后一列会超界。
        let mut grid = div()
            .id(format!("flick-result-grid-{anchor}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(self.metrics_snapshot.row_gap));
        // 显式按列数切行：flex_wrap 会按宽度“能塞几个塞几个”，无法保证真正按列数排。
        // 行不强制 w_full，避免 GPUI 在尾部再计入一次 gap 而把最后一个方块顶出右边缘。
        for row_entries in entries.chunks(columns.max(1)) {
            let mut row = div().flex().gap(px(column_gap));
            for &(item, position) in row_entries {
                row = row.child(self.render_result_tile(item, position, tile_size, ui, cx));
            }
            grid = grid.child(row);
        }
        grid.into_any_element()
    }

    pub(crate) fn render_result_tile(
        &self,
        item: &flick_domain::SearchResult,
        index: usize,
        size: f32,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.panel_state.panel.selection.index;
        let (bg, fg) = if selected {
            (ui.selected_bg, ui.selected_fg)
        } else {
            (ui.result_bg, ui.text)
        };
        let icon = self.render_result_icon(item, tile_icon_size(size), ui);
        let (first_line, second_line) = split_tile_title(&item.title, size);
        let tile = div()
            .id(format!("flick-result-tile-{}", item.id))
            .w(px(size))
            .h(px(size))
            .min_w(px(0.0))
            .overflow_hidden()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_start()
            .gap(px(TILE_LAYER_GAP))
            .pt(px(TILE_INNER_PADDING))
            .pb(px(TILE_INNER_PADDING))
            .rounded(px(self.metrics_snapshot.radius_result))
            .border_1()
            .border_color(col(ui.result_border))
            .bg(col(bg))
            .text_color(col(fg))
            .cursor_pointer()
            .hover(|style| style.bg(col(ui.hover_bg)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.panel_state.panel.selection.index != index {
                    this.panel_state.panel.selection.index =
                        index.clamp(0, this.panel_state.panel.selection.total.saturating_sub(1));
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.panel_state.panel.selection.index = index;
                    this.dispatch(UiEvent::Submitted, window, cx);
                    cx.stop_propagation();
                }),
            );
        tile.child(icon)
            .child(render_tile_text_line(&first_line, ui))
            .child(render_tile_text_line(&second_line, ui))
            .into_any_element()
    }

    pub(crate) fn render_result_list(
        &self,
        section: &ResultSection,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor = section.positions.first().copied().unwrap_or(0);
        let mut list = div()
            .id(format!("flick-result-list-{anchor}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(self.metrics_snapshot.row_gap));
        for (item, position) in section.items.iter().zip(section.positions.iter().copied()) {
            list = list.child(self.render_result_list_row(item, position, ui, cx));
        }
        list.into_any_element()
    }

    pub(crate) fn render_result_list_row(
        &self,
        item: &flick_domain::SearchResult,
        index: usize,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.panel_state.panel.selection.index;
        let (bg, fg) = if selected {
            (ui.selected_bg, ui.selected_fg)
        } else {
            (ui.result_bg, ui.text)
        };
        let icon = self.render_result_icon(item, 20.0, ui);
        let mut row = div()
            .id(format!("flick-result-row-{}", item.id))
            .h(px(self.metrics_snapshot.row_height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px_3()
            .rounded(px(self.metrics_snapshot.radius_row))
            .border_1()
            .border_color(col(ui.result_border))
            .bg(col(bg))
            .text_color(col(fg))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.panel_state.panel.selection.index != index {
                    this.panel_state.panel.selection.index =
                        index.clamp(0, this.panel_state.panel.selection.total.saturating_sub(1));
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.panel_state.panel.selection.index = index;
                    this.dispatch(UiEvent::Submitted, window, cx);
                    cx.stop_propagation();
                }),
            );

        row = row.child(
            div()
                .w(px(24.0))
                .h(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon),
        );

        // 标题：有 `matched_range` 时把命中片段单独染成高亮块。
        let mut title_row = div().flex().items_center();
        if let Some((before, matched, after)) = split_title_by_range(
            &item.title,
            item.highlight.as_ref().map(|h| (h.start, h.end)),
        ) {
            let chip_bg = if selected { ui.surface } else { ui.selected_bg };
            if !before.is_empty() {
                title_row = title_row.child(Label::new(before));
            }
            title_row = title_row.child(
                div()
                    .rounded(px(3.0))
                    .px(px(1.0))
                    .bg(col(chip_bg))
                    .text_color(col(ui.selected_fg))
                    .child(Label::new(matched)),
            );
            if !after.is_empty() {
                title_row = title_row.child(Label::new(after));
            }
        } else {
            title_row = title_row.child(Label::new(item.title.clone()).truncate());
        }
        let mut text_col = div()
            .flex()
            .flex_col()
            .min_w(px(0.0))
            .justify_center()
            .child(title_row);
        if let Some(subtitle) = &item.subtitle {
            text_col = text_col.child(
                Label::new(subtitle.clone())
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted))
                    .truncate(),
            );
        }
        row = row.child(text_col);
        if let Some(badge) = item.entry.display_badge().as_ref() {
            row = row.child(
                div()
                    .rounded_full()
                    .px_2()
                    .bg(col(ui.selected_bg))
                    .text_color(col(ui.selected_fg))
                    .child(Label::new(badge.clone())),
            );
        }
        row.into_any_element()
    }

    pub(crate) fn render_recent_row(
        &self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !recent_section_visible(
            &self.panel_state.panel,
            self.panel_state.show_recent,
            &self.panel_state.recent,
        ) {
            return None;
        }
        let size = recent_tile_size(&self.metrics_snapshot);
        let mut row = div()
            .id("flick-recent-row")
            .w_full()
            .h(px(size))
            .flex()
            .items_center()
            .gap(px(self.metrics_snapshot.row_gap))
            .min_w(px(0.0))
            .overflow_x_scroll()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        for entry in &self.panel_state.recent {
            let title = recent_tile_title(entry);
            let name = if entry.plugin_name.is_empty() {
                entry.plugin_id.clone()
            } else {
                entry.plugin_name.clone()
            };
            let action_id = entry.action_id.clone();
            let item_id = entry.item_id.clone();
            let handle = entry.handle.clone();
            let title_for_display = entry.title.clone();
            let bytes = entry
                .plugin_icon
                .as_deref()
                .and_then(|key| self.panel_state.icon_cache.get(key).cloned().flatten());
            let (first_line, second_line) = split_tile_title(&title, size);
            let icon_size = tile_icon_size(size);
            let icon = match bytes {
                Some(bytes) => render_svg_image(&bytes, icon_size),
                None => div()
                    .w(px(icon_size))
                    .h(px(icon_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Label::new(name.chars().next().map(String::from).unwrap_or_default())
                            .text_size(px(16.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .into_any_element(),
            };
            let tile = div()
                .id(format!("flick-recent-{}", entry.action_id.as_str()))
                .w(px(size))
                .h(px(size))
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .justify_start()
                .gap(px(TILE_LAYER_GAP))
                .pt(px(TILE_INNER_PADDING))
                .pb(px(TILE_INNER_PADDING))
                .rounded(px(self.metrics_snapshot.radius_result))
                .border_1()
                .border_color(col(ui.result_border))
                .bg(col(ui.result_bg))
                .cursor_pointer()
                .text_color(col(ui.text))
                .hover(|style| style.bg(col(ui.hover_bg)));
            row = row.child(
                tile.child(icon)
                    .child(render_tile_text_line(&first_line, ui))
                    .child(render_tile_text_line(&second_line, ui))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            // 点击方块执行对应条目：统一 `Invoke`（无代次）。provider
                            // 结果带 item_id，并把记录里保存的 handle（序列化的
                            // `ActionInput`，含 fields.id 等绑定字段）反序列化还原为
                            // 输入，否则 apps 等会退化成「无输入」分支返回空数组。
                            let invocation_id = flick_domain::InvocationId::new();
                            this.panel_state.panel.active_invocation = Some(invocation_id);
                            let item = item_id.clone().unwrap_or_default();
                            let search_input = handle
                                .as_deref()
                                .and_then(|json| {
                                    serde_json::from_str::<flick_domain::ActionInput>(json).ok()
                                })
                                .unwrap_or_else(flick_domain::ActionInput::none);
                            let display = (!item.is_empty()).then(|| flick_domain::EntryDisplay {
                                title: title_for_display.clone(),
                                subtitle: None,
                                icon: None,
                                badge: None,
                                plugin_id: None,
                                plugin_name: None,
                            });
                            let command = UiToHost::Invoke {
                                generation: None,
                                result_id: String::new(),
                                invocation_id,
                                entry: flick_domain::Entry::Invocation(
                                    flick_domain::EntryInvocation {
                                        action_id: action_id.clone(),
                                        item_id: item,
                                        input: search_input,
                                        display,
                                    },
                                ),
                            };
                            let _ = this.host_tx.send(command);
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(SECTION_GAP))
                .child(
                    div()
                        .w_full()
                        .h(px(SECTION_HEADER_HEIGHT))
                        .flex()
                        .items_center()
                        .child(
                            Label::new(RECENT_SECTION_TITLE)
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                )
                .child(row)
                .into_any_element(),
        )
    }
}
