//! Ctrl+D 分离出来的 Surface 独立窗口视图。
//!
//! 内容为原生 Surface 视图；不订阅 daemon 事件、不跟随后续搜索。
//! 窗口的创建与销毁由 `lib.rs` 的应用级事件泵统一管理：本视图只负责渲染，并在
//! Esc 时通过 `close_tx` 请求泵在窗口更新帧之外 `remove_window`。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::{
    SurfaceGeometry, SurfaceSessionId, SurfaceSize, UiToHost, WindowControlStyle,
};
use flick_ui::native::{
    NativeSurface, NativeSurfaceHost, NativeSurfaceInit, NativeSurfaceRegistry,
};
use flick_ui::col;
use flick_ui::style::SurfaceStyle;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::label::Label;

use gpui_kit::*;
use tokio::sync::mpsc;
use crate::panel::plugin_icon_bytes;
use crate::theme;
use crate::view::title_bar::{SearchSlot, TitleBar, TitleBarActions, TitleIcon};
use super::CloseDetached;
use crate::window_controls;

/// 独立窗口逻辑宽度（与搜索面板一致，统一取 `theme::PANEL_WIDTH`）。
pub const DETACHED_WIDTH: f32 = theme::PANEL_WIDTH;
/// 独立窗口最小高度。
pub const DETACHED_MIN_HEIGHT: f32 = 160.0;
/// 独立窗口最大高度（超出内容滚动）。
pub const DETACHED_MAX_HEIGHT: f32 = 720.0;
/// 独立窗口最小宽度。
pub const DETACHED_MIN_WIDTH: f32 = 320.0;
/// 独立窗口最大宽度。
pub const DETACHED_MAX_WIDTH: f32 = 1200.0;
/// 除顶栏与上下内边距之外，内容区至少保留的高度。
pub const DETACHED_MIN_CONTENT_HEIGHT: f32 = 200.0;
/// 卡片上下内边距。
pub const DETACHED_PAD_V: f32 = 16.0;
/// 级联错开步长。
pub const DETACHED_CASCADE_STEP: f32 = 24.0;
/// 级联错开回绕数量。
pub const DETACHED_CASCADE_WRAP: usize = 8;
/// 独立窗顶栏在无搜索框时的高度（有搜索框时用 `crate::PANEL_INPUT_HEIGHT`）。
pub const DETACHED_TITLEBAR_HEIGHT: f32 = 44.0;

/// 由主题构造 Surface 渲染样式。
///
/// 独立窗口的**尺寸估算**与**渲染**共用这一个构造入口，使两者的布局字段
/// （pad/row_gap/line_height/section_gap 等）不可能漂移——这也是 `detached_size`
/// 接收 `&SurfaceStyle` 的原因（见 Minor #4）。
pub(crate) fn surface_style(theme: &flick_domain::theme::ThemeSnapshot) -> SurfaceStyle {
    SurfaceStyle::from_theme(theme)
}

/// 由是否有搜索框与插件声明的几何计算独立窗口尺寸（宽, 高）。
///
/// 原生 Surface 自绘内容，宿主不再估算内容高度；未声明尺寸时给一个默认高度，
/// 窗口可手动缩放。声明了 `geometry.size` 时按插件要求取值，再夹进
/// `[DETACHED_MIN_WIDTH, DETACHED_MAX_WIDTH] × [DETACHED_MIN_HEIGHT, DETACHED_MAX_HEIGHT]`，
/// 避免插件给出无法使用（甚至为负）的尺寸。
/// 内容上方始终保留一条顶栏：有搜索框时与面板搜索行同高，否则用
/// `DETACHED_TITLEBAR_HEIGHT`；高度不足时以顶栏 + 最小内容区为准。
pub fn detached_size(needs_search: bool, geometry: Option<&SurfaceGeometry>) -> (f32, f32) {
    let title_h = if needs_search {
        crate::PANEL_INPUT_HEIGHT
    } else {
        DETACHED_TITLEBAR_HEIGHT
    };
    let min_h = title_h + DETACHED_MIN_CONTENT_HEIGHT + DETACHED_PAD_V * 2.0;
    let default_h = (title_h + 360.0 + DETACHED_PAD_V * 2.0)
        .clamp(DETACHED_MIN_HEIGHT, DETACHED_MAX_HEIGHT);
    match geometry.and_then(|geometry| geometry.size) {
        Some(size) => {
            let size = size.clamp(
                SurfaceSize::new(DETACHED_MIN_WIDTH, DETACHED_MIN_HEIGHT),
                SurfaceSize::new(DETACHED_MAX_WIDTH, DETACHED_MAX_HEIGHT),
            );
            (size.width, size.height.max(min_h).min(DETACHED_MAX_HEIGHT))
        }
        None => (DETACHED_WIDTH, default_h),
    }
}

/// 计算独立窗口在给定显示器内的最终 bounds `(x, y, w, h)`。
///
/// 基准位置与搜索面板同源（水平居中；`y = origin_y + PANEL_TOP_MARGIN +
/// PANEL_INPUT_HEIGHT + 24`），尺寸来自 `geometry.size`（见 [`detached_size`]）。
///
/// 之后叠加 `cascade_offset(index)`，再把窗口**完整**夹进显示器：高度先按屏高
/// 截断，再逐轴夹取 x/y，保证窗口完整可见且只移动最小距离（固定默认高度在
/// 小屏上会贴底）。纯函数，便于单测。
pub fn detached_bounds(
    theme: &flick_domain::theme::ThemeSnapshot,
    display: (f32, f32, f32, f32),
    index: usize,
    needs_search: bool,
    geometry: Option<&SurfaceGeometry>,
) -> (f32, f32, f32, f32) {
    let (ox, oy, screen_w, screen_h) = display;
    let _ = theme;
    let (w, h) = detached_size(needs_search, geometry);
    let (dx, dy) = cascade_offset(index);

    let base_x = ox + (screen_w - w) / 2.0;
    let base_y = oy + crate::PANEL_TOP_MARGIN + crate::PANEL_INPUT_HEIGHT + 24.0;

    // 高度不得超过显示器可用高度（保证窗口完整可见）。
    let h = h.min(screen_h);

    let x_min = ox;
    let x_max = ox + screen_w - w;
    let y_min = oy;
    let y_max = oy + screen_h - h;

    // 夹取到 `[lo, hi]`；若可用区间为负（显示器比窗口还小），退化为贴住 lo。
    let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.max(lo).min(hi) };

    let unclamped_x = base_x + dx;
    let unclamped_y = base_y + dy;

    // 逐轴夹取即可：固定默认高度在 1366x768 这类小屏上必然越过底边，若沿用
    // 「整体回落到 (ox+40, oy+120)」会把水平居中一起丢掉。夹取只移动最小距离，
    // 且窗口始终完整落在屏内。
    let x = clamp(unclamped_x, x_min, x_max);
    let y = clamp(unclamped_y, y_min, y_max);
    (x, y, w, h)
}

/// 第 `index` 个独立窗口相对基准位置的级联偏移。
pub fn cascade_offset(index: usize) -> (f32, f32) {
    let n = (index % DETACHED_CASCADE_WRAP) as f32 * DETACHED_CASCADE_STEP;
    (n, n)
}

/// 独立 Surface 窗口视图。
pub struct DetachedSurfaceView {
    session_id: SurfaceSessionId,
    needs_search: bool,
    /// Surface 声明的搜索框占位文字；`None` 时用 "搜索"。
    #[allow(dead_code)]
    search_placeholder: Option<String>,
    /// 打开 Surface 的参数，顶栏用于读取 `__flick.plugin_name` / `__flick.plugin_icon`。
    params: BTreeMap<String, String>,
    theme: flick_domain::theme::ThemeSnapshot,
    /// 窗口控制按钮风格；`Auto` 由 `window_controls::icon_set` 解析。
    window_controls: WindowControlStyle,
    /// 当前鼠标悬停的按钮；用于切换 hover SVG。
    /// 宿主主题快照；原生 Surface 首次创建与主题切换时读取。
    pub surface_theme: flick_domain::ThemeMode,
    /// 插件原生 Surface；存在时优先于声明式内容渲染。
    native: Option<NativeSurface>,
    focus: FocusHandle,
    /// 搜索框（仅 `needs_search` 时建立），其 Change/Enter 回调到原生视图。
    search_input: Option<Entity<InputState>>,
    /// 搜索框订阅句柄，随视图存活。
    _widget_subs: Vec<Subscription>,
    /// 回送控件/搜索/关闭事件到宿主运行时。
    surface_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级泵销毁本窗口。
    close_tx: mpsc::UnboundedSender<AnyWindowHandle>,
    /// 交互失败的错误提示（红色文本）。
    error: Option<String>,
}

impl DetachedSurfaceView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
            session_id: SurfaceSessionId,
        needs_search: bool,
        search_placeholder: Option<String>,
        window_controls: WindowControlStyle,
        theme: flick_domain::theme::ThemeSnapshot,
        native_surfaces: Arc<NativeSurfaceRegistry>,
        plugin_id: Option<String>,
        surface_id: String,
        params: BTreeMap<String, String>,
        from_plugin_id: Option<String>,
        from_surface_id: Option<String>,
        close_tx: mpsc::UnboundedSender<AnyWindowHandle>,
        surface_tx: mpsc::UnboundedSender<UiToHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let surface_theme = theme.mode;
        let mut widget_subs: Vec<Subscription> = Vec::new();
        let search_input = if needs_search {
            let placeholder = search_placeholder
                .clone()
                .unwrap_or_else(|| "搜索".to_string());
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let sub = cx.subscribe_in(&input, window, |this, state, event, _window, cx| {
                let text = state.read(cx).value().to_string();
                match event {
                    InputEvent::Change => {
                        if let Some(native) = this.native.as_ref() {
                            if let Some(push) = &native.push_search {
                                push(cx, &text);
                            }
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        let submit = this
                            .native
                            .as_ref()
                            .and_then(|n| n.on_search_submit.as_ref())
                            .map(|f| f as *const _ as usize);
                        if let Some(_) = submit {
                            if let Some(native) = this.native.as_ref() {
                                if let Some(callback) = &native.on_search_submit {
                                    callback(cx);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            });
            widget_subs.push(sub);
            Some(input)
        } else {
            None
        };

        let native = plugin_id.as_deref().and_then(|plugin_id| {
            native_surfaces
                .lookup(plugin_id, &surface_id)
                .map(|factory| {
                    let host_session = Some(session_id);
                    let surface_tx_close = surface_tx.clone();
                    let surface_tx_nav = surface_tx.clone();
                    let surface_tx_back = surface_tx.clone();
                    let host = NativeSurfaceHost {
                        close: Rc::new(move |_cx| {
                            if let Some(session_id) = host_session {
                                let _ =
                                    surface_tx_close.send(UiToHost::SurfaceClosed { session_id });
                            }
                        }),
                        navigate: Rc::new(move |_cx, plugin_id, target, params| {
                            if let Some(from_session_id) = host_session {
                                let _ = surface_tx_nav.send(UiToHost::SurfaceNavigate {
                                    from_session_id,
                                    plugin_id: plugin_id.to_string(),
                                    surface_id: target.to_string(),
                                    params,
                                });
                            }
                        }),
                        back: Rc::new(move |_cx| {
                            if let Some(from_session_id) = host_session {
                                let _ =
                                    surface_tx_back.send(UiToHost::SurfaceBack { from_session_id });
                            }
                        }),
                    };
                    let style = surface_style(&theme);
                    let init = NativeSurfaceInit {
                        plugin_id,
                        surface_id: &surface_id,
                        params: &params,
                        from_plugin_id: from_plugin_id.as_deref(),
                        from_surface_id: from_surface_id.as_deref(),
                        theme_snapshot: &theme,
                        style: &style,
                        catalog: None,
                        host,
                    };
                    factory.create(init, cx)
                })
        });

        let view = Self {
            session_id,
            needs_search,
            search_placeholder,
            params,
            theme,
            window_controls,
            surface_theme,
            native,
            focus,
            search_input,
            _widget_subs: widget_subs,
            surface_tx,
            close_tx,
            error: None,
        };
        if let Some(input) = view.search_input.clone() {
            window.focus(&input.focus_handle(cx), cx);
        } else {
            window.focus(&view.focus, cx);
        }
        view
    }

    /// 主题广播：更新配色并请求重绘。
    pub fn set_theme(&mut self, theme: flick_domain::theme::ThemeSnapshot, cx: &mut Context<Self>) {
        self.theme = theme;
        self.surface_theme = self.theme.mode;
        if let Some(native) = self.native.as_ref() {
            let style = surface_style(&self.theme);
            if let Some(apply) = native.apply_theme_snapshot.as_ref() {
                apply(cx, &self.theme, &style);
            } else if let Some(apply) = native.apply_theme.as_ref() {
                apply(cx, self.theme.mode, &style);
            }
        }
        cx.notify();
    }

    /// 设置变更广播：更新窗口控制按钮风格并重绘。
    pub fn set_window_controls(&mut self, style: WindowControlStyle, cx: &mut Context<Self>) {
        self.window_controls = style;
        cx.notify();
    }

    fn on_close(&mut self, _: &CloseDetached, window: &mut Window, _cx: &mut Context<Self>) {
        // 先告知宿主会话已关闭（会话生命周期由运行时负责），
        // 再交给应用级泵在窗口更新帧之外销毁，避免 "window not found"。
        let _ = self.surface_tx.send(UiToHost::SurfaceClosed {
            session_id: self.session_id,
        });
        let _ = self.close_tx.send(window.window_handle());
    }
}

impl Render for DetachedSurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ui, metrics) = theme::resolve(&self.theme);

        let error_row = self.error.clone().map(|message| {
            div()
                .w_full()
                .text_color(col((220, 53, 69, 255)))
                .child(Label::new(message))
        });

        // 主体：原生 Surface 视图；缺失时统一显示不可用占位。
        let body: AnyElement = if let Some(native) = self.native.as_ref() {
            native.view.clone().into_any_element()
        } else {
            div()
                .id("flick-surface-unavailable")
                .w_full()
                .min_h(px(120.0))
                .flex()
                .items_center()
                .justify_center()
                .child(Label::new("页面不可用"))
                .into_any_element()
        };

        // 常驻顶栏：图标（插件 SVG / 插件名）+ 可选搜索框 + 窗口控制。
        let title_bar_h = if self.needs_search {
            crate::PANEL_INPUT_HEIGHT
        } else {
            DETACHED_TITLEBAR_HEIGHT
        };
        let plugin_icon = self.params.get("__flick.plugin_icon").cloned();
        let plugin_name = self.params.get("__flick.plugin_name").cloned();
        let icon = plugin_icon
            .as_deref()
            .and_then(plugin_icon_bytes)
            .map(TitleIcon::plugin);
        let search = match (&self.search_input, self.needs_search) {
            (Some(input), true) => SearchSlot::Input(input.clone()),
            _ => SearchSlot::None,
        };
        let close_tx = self.close_tx.clone();
        let surface_tx = self.surface_tx.clone();
        let session_id = self.session_id;
        // 关闭先告知宿主会话已结束，再请求泵在窗口更新帧之外销毁窗口。
        let actions = TitleBarActions::new(move |_: &mut Self, window: &mut Window, _| {
            let _ = surface_tx.send(UiToHost::SurfaceClosed { session_id });
            let _ = close_tx.send(window.window_handle());
        });
        let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
        let title_bar = TitleBar::new("flick-detached-titlebar", title_bar_h)
            .icon(icon)
            .title(plugin_name.unwrap_or_default())
            .search(search)
            .render(window, actions, icon_set, &ui, &metrics, cx);

        let mut panel = div()
            .id("flick-detached-panel")
            // 初始窗口宽度由 `detached_bounds` 用 `DETACHED_WIDTH` 决定；这里必须
            // 跟随窗口实际宽度，否则最大化/手动拉伸时只有高度变化，内容仍被固定
            // 在面板宽度内。
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(metrics.radius_panel))
            .bg(col(ui.panel_bg))
            .text_color(col(ui.text))
            // 上边距为 0：标题栏内容自身的上下留白相等，使文字/控制按钮
            // 到窗口上边缘的距离，与到插件绘制区域的距离一致。
            .px(px(DETACHED_PAD_V))
            .pt(px(0.0))
            .pb(px(DETACHED_PAD_V))
            // 卡片空白处拖动整个窗口。
            .on_mouse_down(MouseButton::Left, |_ev, window, _cx| {
                window.start_window_move()
            })
            .child(title_bar);
        if let Some(row) = error_row {
            panel = panel.child(row);
        }
        panel = panel.child(
            div()
                .id("flick-detached-surface")
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                // 插件绘制区与搜索框共用 13px 圆角和不透明底色。
                .rounded(px(metrics.radius_card))
                .overflow_hidden()
                .bg(col(ui.panel_bg))
                .child(
                    div()
                        .id("flick-detached-surface-scroll")
                        .w_full()
                        .h_full()
                        .overflow_y_scroll()
                        // 内容区吞掉鼠标按下，避免在文字上拖动窗口。
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .child(body),
                ),
        );

        div()
            .id("flick-detached-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .track_focus(&self.focus)
            .key_context("FlickDetached")
            .on_action(cx.listener(Self::on_close))
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 注意：不要 `use super::*`——父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进
    // 作用域，令内置 `#[test]` 解析到 gpui 宏而递归爆栈（与 crate 根 `theme_config_tests`
    // 同因）。只显式引入被测项。
    use super::{
        DETACHED_MAX_HEIGHT, DETACHED_MIN_CONTENT_HEIGHT, DETACHED_MIN_HEIGHT,
        DETACHED_MIN_WIDTH, DETACHED_PAD_V, DETACHED_TITLEBAR_HEIGHT, DETACHED_WIDTH,
        cascade_offset, detached_bounds, detached_size,
    };
    use crate::theme::ThemeMode;
    use flick_domain::{SurfaceGeometry, SurfacePosition, SurfaceSize};

    fn theme(mode: ThemeMode) -> flick_domain::theme::ThemeSnapshot {
        flick_domain::theme::ThemeSnapshot::builtin(mode.into())
    }
    use crate::panel::DetachPayload;

    #[test]
    fn detached_payload_round_trip_keeps_surface_id() {
        let payload = DetachPayload {
            session_id: None,
            needs_search: false,
            search_placeholder: None,
            plugin_id: Some("demo".into()),
            surface_id: "page".into(),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
            geometry: None,
        };
        assert_eq!(payload.surface_id, "page");
    }

    /// 1366x768 显示器：`(x, y, w, h)`。
    const DISPLAY_1366X768: (f32, f32, f32, f32) = (0.0, 0.0, 1366.0, 768.0);

    #[test]
    fn detached_size_always_includes_titlebar() {
        let (_, with_search) = detached_size(true, None);
        let (_, without_search) = detached_size(false, None);
        assert_eq!(
            with_search,
            without_search + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
    }

    #[test]
    fn detached_size_clamps_to_min_and_max() {
        let (w, h) = detached_size(false, None);
        assert_eq!(w, DETACHED_WIDTH);
        assert!(h >= DETACHED_MIN_HEIGHT && h <= DETACHED_MAX_HEIGHT);
    }

    /// 固定默认高度在 1366x768 上越过底边：水平仍居中，垂直贴底夹入屏内。
    #[test]
    fn detached_bounds_normal_case_stays_centered() {
        let (x, y, w, h) = detached_bounds(
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
            None,
        );
        assert_eq!(w, DETACHED_WIDTH);
        // 水平居中：(1366 - 800) / 2 = 283。
        assert_eq!(x, (1366.0 - DETACHED_WIDTH) / 2.0);
        // 基准 y = 300 + 64 + 24 = 388，加上默认高度后越过底边，向上夹到贴底。
        assert_eq!(y, DISPLAY_1366X768.3 - h);
    }

    /// 高窗口在 1366x768 上：高度与 y 被夹取，窗口整体落在屏内（y + h <= 屏高）。
    #[test]
    fn detached_bounds_clamps_y_and_height_to_fit() {
        let (x, y, w, h) = detached_bounds(
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
            None,
        );
        assert_eq!(w, DETACHED_WIDTH);
        assert!(h <= DETACHED_MAX_HEIGHT);
        assert!(h <= 768.0);
        assert!(y >= 0.0);
        assert!(y + h <= 768.0, "window bottom {} exceeds screen", y + h);
        assert!(x >= 0.0 && x + w <= 1366.0);
    }

    /// 级联偏移把窗口推向右缘时：x 被夹回，窗口完整落在屏内。
    #[test]
    fn detached_bounds_cascade_near_right_edge_clamps_x() {
        // 800 宽：居中基准 x=(800-666)/2=67，index 7 级联 +168 => 越右缘。
        let display = (0.0f32, 0.0f32, 800.0f32, 600.0f32);
        let (x, y, w, h) =
            detached_bounds(&theme(ThemeMode::Dark), display, 7, false, None);
        assert_eq!(w, DETACHED_WIDTH);
        assert!(x >= 0.0, "x {x} < left edge");
        assert!(x + w <= 800.0, "window right {} exceeds 800", x + w);
        assert!(y >= 0.0 && y + h <= 600.0);
    }

    #[test]
    fn cascade_offset_wraps() {
        assert_eq!(cascade_offset(0), (0.0, 0.0));
        assert_eq!(cascade_offset(3), (72.0, 72.0));
        assert_eq!(cascade_offset(8), (0.0, 0.0));
    }

    /// 插件声明尺寸：宽度/高度按声明值，低于最小值时夹到最小值。
    #[test]
    fn detached_size_honours_declared_geometry() {
        let geometry = SurfaceGeometry {
            position: SurfacePosition::CursorMonitor,
            size: Some(SurfaceSize::new(520.0, 300.0)),
            offset: None,
        };
        let (w, h) = detached_size(false, Some(&geometry));
        assert_eq!(w, 520.0);
        assert_eq!(h, 300.0);

        // 过小的声明值被夹到最小可显示尺寸（顶栏 + 最小内容区）。
        let tiny = SurfaceGeometry {
            position: SurfacePosition::CursorMonitor,
            size: Some(SurfaceSize::new(10.0, 10.0)),
            offset: None,
        };
        let (w, h) = detached_size(false, Some(&tiny));
        assert_eq!(w, DETACHED_MIN_WIDTH);
        assert_eq!(
            h,
            DETACHED_TITLEBAR_HEIGHT + DETACHED_MIN_CONTENT_HEIGHT + DETACHED_PAD_V * 2.0
        );
    }



    #[test]
    fn detached_bounds_search_row_replaces_titlebar_height() {
        let without = detached_bounds(
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
            None,
        );
        let with = detached_bounds(
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            true,
            None,
        );
        assert_eq!(
            with.3,
            without.3 + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
        assert_eq!(with.2, DETACHED_WIDTH);
    }
}
