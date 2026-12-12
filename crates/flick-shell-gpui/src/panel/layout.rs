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
/// 补参搜索模式（借搜索框补参）下不显示：此时结果已被清空、提示也让位给
/// 搜索框占位文字与作用域 chip，最近使用不应填满空白。
pub fn recent_section_visible(
    panel: &PanelState,
    show_recent: bool,
    recent: &[flick_domain::RecentEntry],
) -> bool {
    show_recent
        && !recent.is_empty()
        && panel.opened_surface().is_none()
        && panel.search_mode().is_none()
        && panel.routes.is_empty()
        && panel.last_outcome.is_none()
}

/// 搜索模式底栏是否显示。
///
/// 只在**搜索真的落地之后**显示：结果区有行，或动作回了结果/报错。刚唤出、
/// 空查询停在「最近使用」态、或者只敲了字而结果还没回来时都不显示——底栏报的
/// 是结果与错误，此时报出来的数字是上一批结果，属于过期信息。
///
/// 底栏是否显示会影响窗口高度，所以渲染（`search_mode`）与布局
/// （`content_size`）必须共用这一个判据。
pub fn search_footer_visible(panel: &PanelState) -> bool {
    !panel.routes.is_empty() || panel.last_outcome.is_some()
}

/// Surface 底栏那一块的高度：与内容区之间的间隔 + 底栏本身。
///
/// 只看插件声明，不看当时有没有内容：Surface 在创建**之前**就必须定下窗口
/// 尺寸，只能按声明算，否则底栏一写入窗口就得跳。声明了但暂时没内容的底栏，
/// 渲染侧先不画（见 `PanelView::footer_visible`），位置一直留着。
fn surface_footer_block(open_footer: bool, m: &Metrics) -> f32 {
    if open_footer {
        m.padding_bottom + m.footer_height
    } else {
        0.0
    }
}

/// 面板可用视口上限（逻辑像素）。
///
/// 由窗口真实尺寸换算：`height` 是搜索框以下可用的高度，`width` 是整块屏宽度。
/// 面板自身渲染不跟着视口走（它是固定尺寸的卡片），但**插件声明的尺寸**必须被
/// 它夹住，否则会出现「窗口比屏幕还大」。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportLimit {
    pub width: f32,
    pub height: f32,
}

/// 由内容计算逻辑窗口尺寸（宽, 高）。
///
/// 不带视口约束：Surface 声明多少就取多少（仅做下限夹取），供纯函数单测使用。
pub fn desired_size(state: &AppState, m: &Metrics) -> (f32, f32) {
    let panel = &state.panel;
    let attachments_h = attachment_height(panel);
    // 卡片上下内边距恒为 `padding_h * 2`（`view.rs` 的 `.pt` / `.pb` 都是
    // `padding_h`）。底栏与内容区之间那条 `padding_bottom` 的透明间隔不在
    // 这里算——底栏可见时它被当作底栏的一部分，见 `content_size`。
    let search_vpad = m.padding_h * 2.0;
    if let Some(open) = panel.opened_surface() {
        let declared = state
            .current_surface_size()
            .or_else(|| open.geometry.and_then(|position| position.size()).map(|s| (s.width, s.height)));
        let width = declared.map_or(m.width, |(width, _)| width);
        // 本函数不带视口约束（只给纯函数单测用）：插件声明多高就给多高，
        // 屏幕夹取由 `desired_size_within` 负责。底栏占内容之外的额外一条，
        // 声明的尺寸描述的是内容区。
        let footer_h = surface_footer_block(open.footer, m);
        let height = declared.map_or(m.panel_max_height + footer_h, |(_, h)| h + footer_h);
        let content_floor = m.input_height + attachments_h + search_vpad;
        return (
            width.max(flick_domain::SURFACE_MIN_SIDE),
            height.max(content_floor + footer_h),
        );
    }
    content_size(state, m, None)
}

/// 由内容计算逻辑窗口尺寸，并按真实视口收紧（高度）与放开（宽度）。
///
/// 搜索视图恒为 `m.width`；Surface 可以声明更宽/更窄的窗口，此时面板卡片
/// 跟着变宽（`PanelView` 的根节点是水平居中的，无需额外对齐处理）。
pub fn desired_size_within(
    state: &AppState,
    m: &Metrics,
    limit: Option<ViewportLimit>,
) -> (f32, f32) {
    let panel = &state.panel;
    let attachments_h = attachment_height(panel);
    let search_vpad = m.padding_h * 2.0;
    // 视口上限描述的是**整个窗口**的高度。Surface 分支要在它之内给底栏
    // 留位置，所以底栏高度先从上限里扣掉，剩下的才是内容可以占的高度——
    // 否则夹取后再加 28px 会顶出屏幕底部（越过 `SEARCH_BOTTOM_SAFE`）。
    let viewport_h = limit.map_or(f32::INFINITY, |limit| limit.height);
    // Surface 优先：原生视图占据结果区。插件声明的尺寸按视口夹取；**未声明**
    // 尺寸时回退到面板内容上限（`panel_max_height`），不撑满视口——否则没声明
    // 尺寸的插件（如 IP 信息）会比搜索面板高出几百像素，看起来像尺寸失效。
    // 底栏那一条在这里单独扣减（`footer_height`），不走
    // `Metrics::panel_max_height_with_footer`：后者是「搜索面板的整窗上限」，
    // 而 Surface 的上限由插件声明与视口共同决定。
    if let Some(open) = panel.opened_surface() {
        let declared = state
            .current_surface_size()
            .or_else(|| open.geometry.and_then(|position| position.size()).map(|s| (s.width, s.height)));
        let max_w = limit.map_or(f32::INFINITY, |limit| limit.width);
        let width = declared
            .map_or(m.width, |(width, _)| width)
            .clamp(flick_domain::SURFACE_MIN_SIDE.min(max_w), max_w);
        let footer_h = surface_footer_block(open.footer, m);
        let content_cap = viewport_h - footer_h;
        let height =
            declared.map_or(m.panel_max_height.min(content_cap), |(_, h)| h.min(content_cap));
        let content_floor = m.input_height + attachments_h + search_vpad;
        return (
            width.max(flick_domain::SURFACE_MIN_SIDE),
            clamp_window_height(height.max(content_floor) + footer_h, viewport_h),
        );
    }
    let max_h = viewport_h.min(m.panel_max_height);
    content_size(state, m, Some(max_h))
}

/// 收尾：高度下限也不能把窗口顶出视口。
///
/// 内容下限（输入框 + 附件 + 内边距）在小视口里可能比视口还高，夹取顺序
/// 必须是「先保下限、再压到视口」，否则底栏一加就又冒出去一截。
fn clamp_window_height(height: f32, viewport_h: f32) -> f32 {
    height.min(viewport_h)
}

/// 搜索结果视图的尺寸（宽度恒为 `m.width`）。
fn content_size(state: &AppState, m: &Metrics, max_h: Option<f32>) -> (f32, f32) {
    let panel = &state.panel;
    let attachments_h = attachment_height(panel);
    let search_vpad = m.padding_h * 2.0;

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
    // 底栏只在搜索真的落地之后出现（见 `search_footer_visible`）：有结果才有底栏，
    // 只敲字、结果还没回来那段期间不出现，也不会报上一批结果的过期数字。
    // `max_h` 是整个窗口的上限，底栏要从里面让出位置，而不是把窗口撑过上限；
    // 内容上限（`panel_max_height`）也在这里统一生效，调用方传进来的上限再大
    // 也不会把面板拉高。
    //
    // 底栏那一块高度 = `padding_bottom`（与内容区之间的透明间隔）+ `footer_height`，
    // 与 `view.rs` 里 `.pb(padding_h)` 之上再垫一条 `footer_gap()` 的排版一致。
    let footer_h = if search_footer_visible(panel) {
        m.padding_bottom + m.footer_height
    } else {
        0.0
    };
    let window_h = max_h.unwrap_or(m.panel_max_height_with_footer());
    // 内容上限：没有底栏时是 `panel_max_height`，有底栏时再让出一条底栏——
    // 底栏是「内容之外」的一条，不能挤占内容本该有的高度。
    let content_cap = if footer_h > 0.0 {
        m.panel_max_height
    } else {
        window_h
    };
    let content_h = (window_h - footer_h).min(content_cap);
    let height =
        (m.input_height + recent_h + gap + results_h + attachments_h + search_vpad).min(content_h);
    let minimum = (m.input_height + recent_h + attachments_h + search_vpad).min(content_h);
    (m.width, clamp_window_height(height.max(minimum) + footer_h, window_h))
}

/// 进程外插件要的那扇窗有多大。
///
/// 插件在**自己的进程**里画 Surface，宿主的 `AppState` 里没有它的搜索框、
/// 结果列表、底栏，所以面板那套高度推算用不上：能参考的只有插件声明的
/// 尺寸（`geometry`）与内容上限 `panel_max_height`。
///
/// 声明了高度就按声明来（不缩、不撑）；没声明就给内容上限——这是进程内
/// Surface 的同一个默认值，两种渲染方式在用户眼里应当一致。
pub fn plugin_window_size(
    needs_search: bool,
    geometry: Option<flick_domain::SurfacePosition>,
    m: &Metrics,
) -> (f32, f32) {
    let height = geometry
        .and_then(flick_domain::SurfacePosition::size)
        .map_or(m.panel_max_height, |size| size.height);
    // 搜索框是插件那一侧的，但它的最小高度仍是宿主的约定：窗口矮于一行
    // 搜索框就没法用了。
    let minimum = if needs_search { m.input_height } else { 0.0 };
    (m.width, height.max(minimum))
}

/// 兼容入口：只按高度上限收紧。
pub fn desired_size_with_limit(
    state: &AppState,
    m: &Metrics,
    search_max: Option<f32>,
) -> (f32, f32) {
    match search_max {
        Some(height) => desired_size_within(
            state,
            m,
            Some(ViewportLimit {
                width: f32::INFINITY,
                height,
            }),
        ),
        None => desired_size(state, m),
    }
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
            item_id: None,
            handle: None,
            used_at_secs: 1,
        }
    }

    /// 直接进入 Surface 会话（`restore_surface` 会记录 `surface_search`）。
    fn open_surface(s: &mut AppState, needs_search: bool) {
        open_surface_with(s, needs_search, None);
    }

    fn open_surface_with(
        s: &mut AppState,
        needs_search: bool,
        geometry: Option<flick_domain::SurfacePosition>,
    ) {
        open_surface_footer(s, needs_search, geometry, false);
    }

    /// 与 [`open_surface_with`] 相同，但可指定底栏开关。
    fn open_surface_footer(
        s: &mut AppState,
        needs_search: bool,
        geometry: Option<flick_domain::SurfacePosition>,
        footer: bool,
    ) {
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
                rendered_by_plugin: false,
                geometry,
                footer,
            },
            String::new(),
            needs_search,
            Instant::now(),
        );
    }

    /// 插件没声明尺寸时，窗口与进程内 Surface 的默认值一致。
    #[test]
    fn plugin_window_defaults_to_the_content_cap() {
        let m = Metrics::default();
        let (w, h) = plugin_window_size(false, None, &m);
        assert_eq!(w, m.width);
        assert_eq!(h, m.panel_max_height);
    }

    /// 声明了尺寸就照声明来——插件自己知道自己要多大。
    #[test]
    fn plugin_window_honours_the_declared_size() {
        let m = Metrics::default();
        let geometry = Some(flick_domain::SurfacePosition::sized(420.0, 190.0));
        let (_, h) = plugin_window_size(false, geometry, &m);
        assert_eq!(h, 190.0);
    }

    /// 需要搜索框时窗口不能矮于一行搜索框。
    #[test]
    fn plugin_window_keeps_room_for_the_search_box() {
        let m = Metrics::default();
        let geometry = Some(flick_domain::SurfacePosition::sized(420.0, 10.0));
        let (_, h) = plugin_window_size(true, geometry, &m);
        assert_eq!(h, m.input_height);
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
        let m = Metrics::default();
        let (w, h) = desired_size(&s, &m);
        assert_eq!(w, PANEL_WIDTH);
        // 刚唤出、没搜索过：只有输入行 + 上下内边距，不带底栏。
        assert_eq!(h, m.input_height + m.padding_h * 2.0);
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
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        assert_eq!(
            h,
            m.input_height + ATTACHMENT_ROW_HEIGHT + m.padding_bottom + m.padding_h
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
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        assert_eq!(
            h,
            m.input_height + ATTACHMENT_IMAGE_HEIGHT + m.padding_bottom + m.padding_h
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
        let m = Metrics::default();
        let (_w, h) = desired_size(&s, &m);
        // 底栏从内容上限里让出高度，窗口总高 = 内容上限 + 底栏，而不是把
        // 窗口撑过上限。
        assert_eq!(h, m.panel_max_height_with_footer());
        // 600 的视口放不下「内容上限 + 底栏」，内容区只能让位给底栏。
        let (_w, h) = desired_size_with_limit(&s, &m, Some(m.panel_max_height));
        assert_eq!(h, m.panel_max_height);
        // 更大的视口也只到内容上限：底栏不是「结果变多了」的理由。
        let (_w, h) = desired_size_with_limit(&s, &m, Some(900.0));
        assert_eq!(h, m.panel_max_height);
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

    /// 未声明尺寸的原生 Surface 回退到面板内容上限（`panel_max_height`），
    /// 视口更矮时按视口夹取——不能撑满视口，否则比搜索面板高出一大截。
    #[test]
    fn undeclared_surface_falls_back_to_panel_max_height() {
        let mut s = state();
        open_surface(&mut s, true);
        let m = Metrics::default();
        let (_, h) = desired_size_with_limit(&s, &m, Some(444.0));
        assert_eq!(h, 444.0, "viewport shorter than the cap wins");
        let (_, h) = desired_size_with_limit(&s, &m, Some(900.0));
        // 未声明尺寸且未声明底栏：回退到内容上限，不加底栏。
        assert_eq!(h, m.panel_max_height, "taller viewport keeps the cap");
        let (_, h) = desired_size(&s, &m);
        assert_eq!(h, m.panel_max_height);
    }

    /// 内嵌 Surface 可以声明比搜索框更宽的窗口；高度收窄，宽度按声明值
    /// （仍夹在 `SURFACE_MIN_SIDE` 与屏幕宽度之间）。
    #[test]
    fn embedded_surface_honours_declared_size() {
        let mut s = state();
        open_surface_with(
            &mut s,
            true,
            Some(flick_domain::SurfacePosition::sized(520.0, 300.0)),
        );
        let m = Metrics::default();
        let (w, h) = desired_size_with_limit(&s, &m, Some(444.0));
        assert_eq!(w, 520.0, "embedded surface follows the declared width");
        assert_eq!(h, 300.0);
        // 超过视口上限时按上限夹取。
        let (_, h) = desired_size_with_limit(&s, &m, Some(200.0));
        assert_eq!(h, 200.0);
        // 未声明尺寸时与搜索框同宽、高度回退到 `panel_max_height`。
        open_surface(&mut s, true);
        let (w, h) = desired_size_with_limit(&s, &m, Some(444.0));
        assert_eq!((w, h), (m.width, 444.0));
    }

    /// 声明值低于下限（200）时被夹到 200；宽度超过屏幕时夹到屏幕宽。
    #[test]
    fn embedded_surface_size_is_clamped_to_floor_and_screen() {
        let m = Metrics::default();
        let mut s = state();
        open_surface_with(
            &mut s,
            true,
            Some(flick_domain::SurfacePosition::sized(10.0, 10.0)),
        );
        let (w, _) = desired_size_within(
            &s,
            &m,
            Some(ViewportLimit {
                width: 1280.0,
                height: 600.0,
            }),
        );
        assert_eq!(w, flick_domain::SURFACE_MIN_SIDE);

        open_surface_with(
            &mut s,
            true,
            Some(flick_domain::SurfacePosition::sized(5000.0, 300.0)),
        );
        let (w, _) = desired_size_within(
            &s,
            &m,
            Some(ViewportLimit {
                width: 1280.0,
                height: 600.0,
            }),
        );
        assert_eq!(w, 1280.0);
    }

    /// 运行态尺寸优先于注册期声明值；Surface 关闭后立刻回到搜索框尺寸。
    #[test]
    fn runtime_surface_size_overrides_declared_and_resets_on_close() {
        let m = Metrics::default();
        let mut s = state();
        open_surface_with(
            &mut s,
            true,
            Some(flick_domain::SurfacePosition::sized(520.0, 300.0)),
        );
        assert_eq!(desired_size(&s, &m).0, 520.0);

        // 插件按自身内容请求更大尺寸：面板立刻跟随；只给尺寸时位置为 None。
        assert!(s.set_surface_geometry(None, Some((880.0, 560.0))));
        let (w, h) = desired_size_within(
            &s,
            &m,
            Some(ViewportLimit {
                width: 1280.0,
                height: 600.0,
            }),
        );
        assert_eq!((w, h), (880.0, 560.0));
        assert_eq!(s.current_surface_position(), None);

        // 位置请求单独生效，尺寸沿用上一步的值。
        assert!(s.set_surface_geometry(Some((120.0, 40.0)), Some((880.0, 560.0))));
        assert_eq!(s.current_surface_position(), Some((120.0, 40.0)));
        assert_eq!(s.current_surface_size(), Some((880.0, 560.0)));

        // 同值重复请求不再触发重排。
        assert!(!s.set_surface_geometry(Some((120.0, 40.0)), Some((880.0, 560.0))));

        // 返回搜索框：Surface 会话消失，几何回到搜索面板默认值。
        s.panel.update(flick_application::PanelEvent::SurfaceBack);
        assert_eq!(s.current_surface_size(), None);
        assert_eq!(s.current_surface_position(), None);
        let (w, _) = desired_size_within(
            &s,
            &m,
            Some(ViewportLimit {
                width: 1280.0,
                height: 600.0,
            }),
        );
        assert_eq!(w, m.width);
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

    /// 补参搜索模式（NeedsInput 借搜索框补参）下不显示「最近使用」。
    #[test]
    fn recent_section_hidden_in_needs_input_search_mode() {
        use flick_application::PanelEvent;
        use flick_domain::{ActionOutcome, InvocationId};

        let mut s = state();
        s.panel.update_at(
            PanelEvent::Show {
                activation_token: None,
            },
            Instant::now(),
        );
        let invocation_id = InvocationId::new();
        s.panel.active_invocation = Some(invocation_id);
        s.panel.update_at(
            PanelEvent::InvocationCompleted {
                invocation_id,
                outcome: ActionOutcome::NeedsInput {
                    field: "query".into(),
                    label: "Google".into(),
                    placeholder: "在 Google 搜索…".into(),
                    prefill: String::new(),
                },
                plugin_icon: None,
            },
            Instant::now(),
        );
        assert!(
            s.panel.search_mode().is_some(),
            "前置条件：应已进入搜索模式"
        );
        let entries = vec![test_recent_entry()];
        assert!(
            !recent_section_visible(&s.panel, true, &entries),
            "补参搜索模式下不应渲染最近使用"
        );
    }

    /// 带底栏的 Surface：窗口高度 = 内容 + 底栏，其余（最小高度）不变。
    #[test]
    fn footer_adds_height_to_surface_window() {
        let m = Metrics::default();
        let mut plain = state();
        open_surface(&mut plain, false);
        let mut with_footer = state();
        open_surface_footer(&mut with_footer, false, None, true);

        let (w_plain, h_plain) = desired_size(&plain, &m);
        let (w_footer, h_footer) = desired_size(&with_footer, &m);
        assert_eq!(w_plain, w_footer);
        // 未声明尺寸：回退到 内容上限 / 内容上限 + 底栏那一块；差额只能是底栏那块。
        assert_eq!(h_plain, m.panel_max_height);
        assert_eq!(h_footer - h_plain, m.padding_bottom + m.footer_height);

        let (_, h_plain) = desired_size_with_limit(&plain, &m, None);
        let (_, h_footer) = desired_size_with_limit(&with_footer, &m, None);
        assert_eq!(
            (h_plain, h_footer),
            (m.panel_max_height, m.panel_max_height_with_footer())
        );
    }

    /// 视口上限描述整个窗口：带底栏的 Surface 也必须整体留在视口内。
    #[test]
    fn footer_never_pushes_surface_past_viewport() {
        let m = Metrics::default();
        let mut s = state();
        open_surface_footer(
            &mut s,
            false,
            Some(flick_domain::SurfacePosition::sized(800.0, 900.0)),
            true,
        );
        let limit = 756.0;
        let (_, h) = desired_size_with_limit(&s, &m, Some(limit));
        assert!(h <= limit, "height {h} exceeds viewport {limit}");
        // 对照：同尺寸但不带底栏，底栏高度不该被多扣一次。
        open_surface_footer(
            &mut s,
            false,
            Some(flick_domain::SurfacePosition::sized(800.0, 900.0)),
            false,
        );
        let (_, h) = desired_size_with_limit(&s, &m, Some(limit));
        assert_eq!(h, limit, "不带底栏时应正好顶满视口");

        // 声明尺寸小于视口时应完整保留，并在其之外再加底栏。
        open_surface_footer(
            &mut s,
            false,
            Some(flick_domain::SurfacePosition::sized(800.0, 300.0)),
            true,
        );
        let (_, h) = desired_size_with_limit(&s, &m, Some(limit));
        assert_eq!(h, 300.0 + m.padding_bottom + m.footer_height);
    }

    /// 视口极矮（小于内容下限：输入框 + 图片附件 + 内边距）时，
    /// 窗口也绝不能顶出视口——这是底栏引入前就存在、且最容易再犯的一类越界。
    #[test]
    fn tiny_viewport_still_caps_window_height() {
        let m = Metrics::default();
        let mut s = state();
        s.panel.input.image = Some(flick_domain::ImageData {
            mime: "image/png".into(),
            bytes: vec![0, 1, 2],
        });
        // 没搜索过，不带底栏：下限就是输入框 + 图片附件 + 上下内边距。
        let floor = m.input_height + ATTACHMENT_IMAGE_HEIGHT + m.padding_h * 2.0;
        for limit in [120.0, 100.0, 60.0, 20.0] {
            let (_, h) = desired_size_within(
                &s,
                &m,
                Some(ViewportLimit {
                    width: 1280.0,
                    height: limit,
                }),
            );
            assert!(h <= limit, "搜索模式 {h} 超出视口 {limit}");
        }
        // 视口宽裕时内容下限仍然有效，不会把附件挤没。
        let (_, h) = desired_size_within(
            &s,
            &m,
            Some(ViewportLimit {
                width: 1280.0,
                height: 400.0,
            }),
        );
        assert!(h >= floor, "视口够高时应保留下限 {floor}，实际 {h}");

        // Surface 分支同一约束。
        let mut s = state();
        open_surface_footer(&mut s, false, Some(flick_domain::SurfacePosition::sized(800.0, 900.0)), true);
        s.panel.input.image = Some(flick_domain::ImageData {
            mime: "image/png".into(),
            bytes: vec![0, 1, 2],
        });
        for limit in [120.0, 60.0] {
            let (_, h) = desired_size_within(
                &s,
                &m,
                Some(ViewportLimit {
                    width: 1280.0,
                    height: limit,
                }),
            );
            assert!(h <= limit, "Surface 模式 {h} 超出视口 {limit}");
        }
    }

    /// 搜索模式（含普通搜索）不受底栏影响：带结果时仍是内容上限内的紧凑高度。
    #[test]
    fn footer_never_changes_search_window() {
        let m = Metrics::default();
        let mut s = state();
        s.panel.routes = (0..3).map(demo_route).collect();
        let (_, h) = desired_size(&s, &m);
        assert!(
            h <= m.panel_max_height,
            "搜索视图不应超出内容上限，实际 {h}"
        );
    }

    /// 对照组：同一批结果，底栏若**不**显示，窗口理应正好矮一条底栏。
    ///
    /// 这条从另一侧钉住同一个结论（[`footer_appears_only_after_a_search`] 是
    /// 从「最近使用」态涨上去，这条是从「有结果」态掉下来），两边都要求净增量
    /// 恰为一条底栏，任何一处判据漏掉都会让其中一条失败。
    #[test]
    fn removing_footer_shrinks_the_window_by_one_footer() {
        let m = Metrics::default();
        let mut s = state();
        // 「刚唤出」态：没结果、没查询词、没有动作回显。
        assert!(!search_footer_visible(&s.panel));
        let (_, idle) = desired_size(&s, &m);
        s.panel.routes = (0..3).map(demo_route).collect();
        let (_, searched) = desired_size(&s, &m);
        let routes_h = sections_height(&build_result_sections(&s.panel.routes), &m);
        // 搜索后的高度 = 刚唤出态 + 结果区（结果 + 与输入行的间距）+ 底栏那一块
        // （间隔 + 底栏）。
        let footer_block = m.padding_bottom + m.footer_height;
        assert_eq!(searched - idle, routes_h + m.content_gap + footer_block);
    }

    fn demo_route(i: usize) -> flick_domain::SearchResult {
        flick_search::project_route_item(&RouteItem::action(
            ActionId::new(format!("a{i}")).unwrap(),
            format!("T{i}"),
            1.0,
        ))
    }

    /// 底栏只在搜索过后出现：「最近使用」态不占高度，出现时恰好多一条底栏高。
    ///
    /// 「最近使用」态与结果态的区别不只是多了底栏，还多了结果区、少了最近使用
    /// 小节，所以这里比的是**同一状态下底栏开关**的差：判据直接换成「没搜索过」，
    /// 除底栏外其余输入一字不改。
    #[test]
    fn footer_appears_only_after_a_search() {
        let m = Metrics::default();
        let mut s = state();
        s.recent = vec![test_recent_entry()];
        assert!(!search_footer_visible(&s.panel), "「最近使用」态不该显示底栏");
        let (_, idle) = desired_size(&s, &m);

        s.panel.routes = (0..3).map(demo_route).collect();
        assert!(search_footer_visible(&s.panel), "有结果时必须显示底栏");
        let (_, searched) = desired_size(&s, &m);
        let routes_h = sections_height(&build_result_sections(&s.panel.routes), &m);
        // 最近使用小节与结果区**互斥**：结果一落地，原先那份高度就被换掉了。
        let recent_h = recent_section_height(s.recent.len(), &m);
        let footer_block = m.padding_bottom + m.footer_height;
        assert_eq!(
            searched - idle,
            routes_h - recent_h + m.content_gap + footer_block,
            "结果态相对「最近使用」态应多出结果区、间距与底栏那一块"
        );
    }

    /// 只敲字、结果还没回来时不占底栏高度：那时底栏只能报上一批结果的过期数字，
    /// 不如等结果落地再一起出现。
    #[test]
    fn pending_query_does_not_reserve_footer_height() {
        let m = Metrics::default();
        let mut s = state();
        assert!(!search_footer_visible(&s.panel));
        let (_, idle) = desired_size(&s, &m);
        s.panel.query = "git".into();
        assert!(!search_footer_visible(&s.panel), "没结果时不该显示底栏");
        let (_, typed) = desired_size(&s, &m);
        assert_eq!(typed, idle, "只敲字不该改变窗口高度");
    }

    /// Surface 的底栏高度只看插件声明：声明了就一直留着位置，与当时有没有内容
    /// 无关——窗口尺寸在 Surface 创建前就定死，写入状态时不该再跳一下。
    #[test]
    fn surface_footer_block_follows_the_declaration_only() {
        let m = Metrics::default();
        assert_eq!(surface_footer_block(false, &m), 0.0);
        assert_eq!(
            surface_footer_block(true, &m),
            m.padding_bottom + m.footer_height,
            "声明底栏就留出「间隔 + 底栏」"
        );
    }
}
