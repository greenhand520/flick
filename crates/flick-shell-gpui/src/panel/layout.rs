//! 面板布局计算：附件行高度、「最近使用」可见性与窗口目标尺寸。

use crate::panel::search_layout::{build_result_sections, recent_section_height, sections_height};
use crate::panel::state::AppState;
use crate::theme::Metrics;
use flick_application::presenter::PanelState;

/// 附件 chip 行固定高度（文件/图片存在时占用）。
pub const ATTACHMENT_ROW_HEIGHT: f32 = 24.0;
/// 剪贴板图片预览的最大高度（逻辑像素）；宽度在 view 层按 96 等比布局。
pub const ATTACHMENT_IMAGE_HEIGHT: f32 = 64.0;

/// 附件区应占的高度：图片预览优先使用 64px，普通文件 chip 使用 24px。
pub(crate) fn attachment_height(panel: &PanelState) -> f32 {
    if panel.input.image.is_some() {
        ATTACHMENT_IMAGE_HEIGHT
    } else if !panel.input.files.is_empty() {
        ATTACHMENT_ROW_HEIGHT
    } else {
        0.0
    }
}

/// 当前是否应渲染「最近使用」小节。
///
/// 查询为空、开关打开、列表非空且当前没有结果/Surface 时显示。
pub fn recent_section_visible(
    panel: &PanelState,
    show_recent: bool,
    recent: &[flick_domain::RecentEntry],
) -> bool {
    show_recent
        && !recent.is_empty()
        && panel.opened_surface().is_none()
        && panel.routes.is_empty()
        && panel.last_outcome.is_none()
}

/// 由内容计算逻辑窗口尺寸（宽, 高）。
///
/// 用 `None` 的视口上限时退回 `panel_max_height`，供旧测试与 Surface 路径使用。
pub fn desired_size(state: &AppState, m: &Metrics) -> (f32, f32) {
    desired_size_with_limit(state, m, None)
}

/// 由内容计算逻辑窗口尺寸，并允许搜索视图按真实视口收紧最大高度。
pub fn desired_size_with_limit(
    state: &AppState,
    m: &Metrics,
    search_max: Option<f32>,
) -> (f32, f32) {
    let panel = &state.panel;
    let attachments_h = attachment_height(panel);
    // 搜索视图四周统一使用 `padding_h`；Surface 与结果区都从输入行下方开始。
    let search_vpad = m.padding_h * 2.0;
    // Surface 优先：原生视图占据结果区。插件无法上报自身内容高度，因此这里
    // 直接给满可用高度（视口上限与 `panel_max_height` 取小），由内层滚动容器
    // 承担超出部分；否则矮窗口会把插件画面裁掉且无法滚动查看。
    if panel.opened_surface().is_some() {
        let max_h = search_max.unwrap_or(m.panel_max_height);
        let height = m.panel_max_height.min(max_h);
        return (m.width, height.max(m.input_height + attachments_h + search_vpad));
    }

    let has_results = !(panel.routes.is_empty() && panel.last_outcome.is_none());
    let sections = build_result_sections(&panel.routes);
    let results_h = if has_results {
        if sections.is_empty() {
            m.row_height
        } else {
            sections_height(&sections, m)
        }
    } else {
        0.0
    };
    // 有结果时隐藏「最近使用」；空查询才显示该小节。
    let recent_h = if recent_section_visible(&state.panel, state.show_recent, &state.recent) {
        recent_section_height(state.recent.len(), m)
    } else {
        0.0
    };
    let gap = if results_h > 0.0 { m.content_gap } else { 0.0 };
    let max_h = search_max.unwrap_or(m.panel_max_height);
    let height =
        (m.input_height + recent_h + gap + results_h + attachments_h + search_vpad).min(max_h);
    let minimum = (m.input_height + recent_h + attachments_h + search_vpad).min(max_h);
    (m.width, height.max(minimum))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::tests::state;
    use crate::theme::PANEL_WIDTH;
    use flick_domain::{ActionId, RouteItem, SearchInputSnapshot, SurfaceSessionId};
    use std::time::Instant;

    /// 构造一条「最近使用」记录用于抑制逻辑测试。
    fn test_recent_entry() -> flick_domain::RecentEntry {
        flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action"),
            title: "Demo".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1,
        }
    }

    /// 直接进入 Surface 会话（`restore_surface` 会记录 `surface_search`）。
    fn open_surface(s: &mut AppState, needs_search: bool) {
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: SurfaceSessionId::new(),
                needs_search,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
                geometry: None,
            },
            String::new(),
            needs_search,
            Instant::now(),
        );
    }

    #[test]
    fn search_viewport_limit_clamps_window_height() {
        let mut s = state();
        s.panel.routes = (0..200)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let (_, h) = desired_size_with_limit(&s, &Metrics::default(), Some(300.0));
        assert_eq!(h, 300.0);
    }

    #[test]
    fn empty_panel_is_input_only_height() {
        let s = state();
        let (w, h) = desired_size(&s, &Metrics::default());
        assert_eq!(w, PANEL_WIDTH);
        assert_eq!(h, Metrics::default().input_height + Metrics::default().padding_h * 2.0);
    }

    #[test]
    fn attachment_row_adds_height() {
        use flick_domain::{FileInput, InputSource};

        let mut s = state();
        let file = FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        s.panel.input = SearchInputSnapshot::files(vec![file], InputSource::Paste);
        let (_, h) = desired_size(&s, &Metrics::default());
        assert_eq!(
            h,
            Metrics::default().input_height + ATTACHMENT_ROW_HEIGHT
                + Metrics::default().padding_bottom
                + Metrics::default().padding_h
        );
    }

    #[test]
    fn image_attachment_uses_preview_height() {
        use flick_domain::{ImageData, InputSource};

        let mut s = state();
        s.panel.input = SearchInputSnapshot::clipboard_image(
            ImageData {
                mime: "image/png".into(),
                bytes: vec![1, 2, 3],
            },
            InputSource::ClipboardRecent,
        );
        let (_, h) = desired_size(&s, &Metrics::default());
        assert_eq!(
            h,
            Metrics::default().input_height + ATTACHMENT_IMAGE_HEIGHT
                + Metrics::default().padding_bottom
                + Metrics::default().padding_h
        );
    }

    #[test]
    fn desired_size_clamps_to_max_height() {
        let mut s = state();
        s.panel.routes = (0..200)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let (_w, h) = desired_size(&s, &Metrics::default());
        assert_eq!(h, Metrics::default().panel_max_height);
    }

    /// 统一搜索框之后：`needs_search=false` 的 Surface 仍然占一行输入高度。
    #[test]
    fn surface_without_search_keeps_input_height() {
        let mut s = state();
        s.panel.visible = true;
        open_surface(&mut s, false);
        let shown = desired_size(&s, &Metrics::default()).1;
        open_surface(&mut s, true);
        let searchable = desired_size(&s, &Metrics::default()).1;
        assert_eq!(
            shown, searchable,
            "input row height must not depend on needs_search"
        );
    }

    /// 原生 Surface 必须拿到全部可用高度：插件无法上报内容高度，
    /// 矮窗口会把画面裁掉，且内层滚动容器也滚不到被裁掉的部分。
    #[test]
    fn surface_uses_full_available_height() {
        let mut s = state();
        open_surface(&mut s, true);
        let m = Metrics::default();
        let (_, h) = desired_size_with_limit(&s, &m, Some(444.0));
        assert_eq!(h, 444.0, "surface should fill the viewport limit");
        let (_, h) = desired_size(&s, &m);
        assert_eq!(h, m.panel_max_height);
    }

    /// 「最近使用」可见性只取决于面板状态，与主页视图无关。
    #[test]
    fn recent_section_visible_follows_panel_state_only() {
        let panel = PanelState::new();
        assert!(!recent_section_visible(&panel, true, &[]));
        let entries = vec![test_recent_entry()];
        assert!(recent_section_visible(&panel, true, &entries));
        assert!(!recent_section_visible(&panel, false, &entries));
    }
}
