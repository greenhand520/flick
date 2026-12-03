//! Ctrl+D 分离出来的 Surface 独立窗口视图。
//!
//! 内容为分离那一刻的 `SurfaceContent` 快照；不订阅 daemon 事件、不跟随后续搜索。
//! 窗口的创建与销毁由 `lib.rs` 的应用级事件泵统一管理：本视图只负责渲染，并在
//! Esc 时通过 `close_tx` 请求泵在窗口更新帧之外 `remove_window`。

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::{
    SurfaceContent, SurfaceEventKind, SurfaceSessionId, UiToHost, WindowControlStyle,
};
use flick_ui::native::{
    NativeSurface, NativeSurfaceHost, NativeSurfaceInit, NativeSurfaceRegistry,
};
use flick_ui::render::{InputWidgetSpec, col, render_surface_with_inputs};
use flick_ui::style::{SurfaceStyle, estimate_height};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;
use tokio::sync::mpsc;

use crate::theme;
use crate::view::{CloseDetached, collect_inputs};
use crate::window_controls::{self, WindowControlKind};

/// 独立窗口逻辑宽度（与搜索面板一致，统一取 `theme::PANEL_WIDTH`）。
pub const DETACHED_WIDTH: f32 = theme::PANEL_WIDTH;
/// 独立窗口最小高度。
pub const DETACHED_MIN_HEIGHT: f32 = 160.0;
/// 独立窗口最大高度（超出内容滚动）。
pub const DETACHED_MAX_HEIGHT: f32 = 720.0;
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

/// 由 Surface 内容与样式计算独立窗口尺寸（宽, 高）。
///
/// 内容上方始终保留一条顶栏：有搜索框时与面板搜索行同高，否则用
/// `DETACHED_TITLEBAR_HEIGHT`。
pub fn detached_size(
    content: &SurfaceContent,
    style: &SurfaceStyle,
    needs_search: bool,
) -> (f32, f32) {
    let mut content_h = estimate_height(content, style);
    content_h += if needs_search {
        crate::PANEL_INPUT_HEIGHT
    } else {
        DETACHED_TITLEBAR_HEIGHT
    };
    let h = (content_h + DETACHED_PAD_V * 2.0).clamp(DETACHED_MIN_HEIGHT, DETACHED_MAX_HEIGHT);
    (DETACHED_WIDTH, h)
}

/// 计算独立窗口在给定显示器内的最终 bounds `(x, y, w, h)`。
///
/// 基准位置与搜索面板同源（水平居中；`y = origin_y + PANEL_TOP_MARGIN +
/// PANEL_INPUT_HEIGHT + 24`），叠加 `cascade_offset(index)`。随后把窗口**完整**夹进
/// 显示器：高度先按可用高度截断，x 夹到 `[ox, ox+screen_w-w]`、y 夹到
/// `[oy, oy+screen_h-h]`。若「基准 + 尺寸」在夹取前就已经越界，按设计规范回落到
/// `(ox+40, oy+120)` 再夹一次。纯函数，便于单测。
pub fn detached_bounds(
    content: &SurfaceContent,
    theme: &flick_domain::theme::ThemeSnapshot,
    display: (f32, f32, f32, f32),
    index: usize,
    needs_search: bool,
) -> (f32, f32, f32, f32) {
    let (ox, oy, screen_w, screen_h) = display;
    let style = surface_style(theme);
    let (w, h) = detached_size(content, &style, needs_search);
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

    // 基准 + 尺寸越界 → 回落到规范位置；否则沿用基准。之后统一夹一次。
    let overflows = unclamped_x < x_min
        || unclamped_x + w > ox + screen_w
        || unclamped_y < y_min
        || unclamped_y + h > oy + screen_h;
    let (candidate_x, candidate_y) = if overflows {
        (ox + 40.0, oy + 120.0)
    } else {
        (unclamped_x, unclamped_y)
    };

    let x = clamp(candidate_x, x_min, x_max);
    let y = clamp(candidate_y, y_min, y_max);
    (x, y, w, h)
}

/// 第 `index` 个独立窗口相对基准位置的级联偏移。
pub fn cascade_offset(index: usize) -> (f32, f32) {
    let n = (index % DETACHED_CASCADE_WRAP) as f32 * DETACHED_CASCADE_STEP;
    (n, n)
}

/// 独立 Surface 窗口视图。
pub struct DetachedSurfaceView {
    content: SurfaceContent,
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
    control_hover: Option<WindowControlKind>,
    /// 宿主主题快照；原生 Surface 首次创建与主题切换时读取。
    pub surface_theme: flick_domain::ThemeMode,
    /// 插件原生 Surface；存在时优先于声明式内容渲染。
    native: Option<NativeSurface>,
    focus: FocusHandle,
    /// 搜索框（仅 `needs_search` 时建立），其 Change → SearchChanged，
    /// Enter → Submitted{node_id:"__search__"}。
    search_input: Option<Entity<InputState>>,
    /// 回送控件/搜索/关闭事件到宿主运行时。
    surface_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级泵销毁本窗口。
    close_tx: mpsc::UnboundedSender<AnyWindowHandle>,
    /// Surface 内可编辑 Input/TextArea 的控件缓存，按节点 id 复用。
    widgets: HashMap<String, Entity<InputState>>,
    _widget_subs: Vec<Subscription>,
    /// 交互失败的错误提示（红色文本）。
    error: Option<String>,
}

impl DetachedSurfaceView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        content: SurfaceContent,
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
                let kind = match event {
                    InputEvent::Change => {
                        Some(SurfaceEventKind::SearchChanged { text: text.clone() })
                    }
                    InputEvent::PressEnter { .. } => Some(SurfaceEventKind::Submitted {
                        node_id: "__search__".into(),
                        text: text.clone(),
                    }),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let _ = this.surface_tx.send(UiToHost::SurfaceEvent {
                        session_id: this.session_id,
                        kind,
                    });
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

        let mut view = Self {
            content,
            session_id,
            needs_search,
            search_placeholder,
            params,
            theme,
            window_controls,
            control_hover: None,
            surface_theme,
            native,
            focus,
            search_input,
            surface_tx,
            close_tx,
            widgets: HashMap::new(),
            _widget_subs: widget_subs,
            error: None,
        };
        view.sync_widgets(window, cx);
        if let Some(input) = view.search_input.clone() {
            window.focus(&input.focus_handle(cx), cx);
        } else {
            window.focus(&view.focus, cx);
        }
        view
    }

    /// 为当前 Surface 的 Input/TextArea 建立（或复用）可编辑控件并同步值。
    fn sync_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut specs = Vec::new();
        collect_inputs(&self.content.body, &mut specs);
        for spec in specs {
            if !self.widgets.contains_key(&spec.id) {
                let placeholder = spec.placeholder.clone();
                let entity = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    if let Some(p) = &placeholder {
                        state = state.placeholder(p.clone());
                    }
                    state
                });
                self.widgets.insert(spec.id.clone(), entity.clone());
                let node_id = spec.id.clone();
                let sub =
                    cx.subscribe_in(&entity, window, move |this, state, event, _window, cx| {
                        let text = state.read(cx).value().to_string();
                        let kind = match event {
                            InputEvent::Change => Some(SurfaceEventKind::TextChanged {
                                node_id: node_id.clone(),
                                text: text.clone(),
                            }),
                            InputEvent::PressEnter { .. } => Some(SurfaceEventKind::Submitted {
                                node_id: node_id.clone(),
                                text: text.clone(),
                            }),
                            _ => None,
                        };
                        if let Some(kind) = kind {
                            let _ = this.surface_tx.send(UiToHost::SurfaceEvent {
                                session_id: this.session_id,
                                kind,
                            });
                        }
                    });
                self._widget_subs.push(sub);
            }
            if let Some(entity) = self.widgets.get(&spec.id).cloned() {
                let desired = spec.value.clone();
                let w = &mut *window;
                entity.update(cx, |state, cx| {
                    if !state.focus_handle(cx).is_focused(w) {
                        state.set_value(desired.clone(), w, cx);
                    }
                });
            }
        }
    }

    /// 宿主推送的新内容：更新快照、清除错误、重建/同步可编辑控件并重绘。
    pub fn set_content(
        &mut self,
        content: SurfaceContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.content = content;
        self.error = None;
        self.sync_widgets(window, cx);
        cx.notify();
    }

    /// 宿主报告的交互失败：记录错误信息并重绘（内容保持不变）。
    pub fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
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

    /// 鼠标进入/离开某个窗口控制按钮时更新 hover 状态。
    pub(crate) fn set_control_hover(
        &mut self,
        kind: WindowControlKind,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let next = hovered.then_some(kind);
        if self.control_hover != next {
            self.control_hover = next;
            cx.notify();
        }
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ui, metrics) = theme::resolve(&self.theme);
        let style = surface_style(&self.theme);

        // 搜索行（仅插件声明 needs_search 时）。
        let search_row = if self.needs_search {
            self.search_input.clone().map(|input| {
                div()
                    .w_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .rounded(px(metrics.radius_input))
                            .border_1()
                            .border_color(col(ui.input_border))
                            .bg(col(ui.input_bg))
                            .text_color(col(ui.text))
                            .cleanable(true)
                            .with_size(component::Size::Large)
                            .w_full()
                            .px(px(metrics.padding_h)),
                    )
            })
        } else {
            None
        };

        let error_row = self.error.clone().map(|message| {
            div()
                .w_full()
                .text_color(col((220, 53, 69, 255)))
                .child(Label::new(message))
        });

        // 主体：原生 Surface 与声明式内容统一放进同一面板，保证顶栏常驻。
        let body: AnyElement = if let Some(native) = self.native.as_ref() {
            native.view.clone().into_any_element()
        } else {
            // Surface 交互节点的事件回送（session_id 固定为本窗口会话）。
            let session = self.session_id;
            let surface_tx = self.surface_tx.clone();
            let events: Arc<dyn Fn(SurfaceEventKind) + Send + Sync> = Arc::new(move |kind| {
                let _ = surface_tx.send(UiToHost::SurfaceEvent {
                    session_id: session,
                    kind,
                });
            });
            let widgets = &self.widgets;
            let input_widget = |spec: &InputWidgetSpec| {
                widgets.get(spec.id).map(|entity| {
                    Input::new(entity)
                        .appearance(false)
                        .cleanable(true)
                        .with_size(gpui_kit::component::Size::Large)
                        .w_full()
                        .into_any_element()
                })
            };
            render_surface_with_inputs(&self.content, &style, events, &input_widget)
                .into_any_element()
        };

        // 常驻顶栏。
        let title_bar_h = if self.needs_search {
            crate::PANEL_INPUT_HEIGHT
        } else {
            DETACHED_TITLEBAR_HEIGHT
        };
        let mut titlebar = div()
            .id("flick-detached-titlebar")
            .h(px(title_bar_h))
            .w_full()
            .flex()
            .items_center()
            // 标题块与按钮统一 4px 间距；中间占位自动吸收剩余宽度。
            .gap(px(4.0))
            // 与插件卡片内部留白对齐：面板左右 16px + 标题块左外边距 12px，
            // 让文字贴近组件左缘的同时不过分靠近窗口边框，并自然靠近右侧叉。
            .pl(px(12.0))
            // 卡片空白处拖动整个窗口；子控件各自 stop_propagation。
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());

        let plugin_name = self.params.get("__flick.plugin_name").cloned();
        let plugin_icon = self.params.get("__flick.plugin_icon").cloned();
        let leading = if let Some(bytes) = plugin_icon
            .as_deref()
            .and_then(crate::app::plugin_icon_bytes)
        {
            div()
                .id("flick-detached-plugin-icon")
                .w(px(28.0))
                .h(px(28.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::Search).data(bytes.as_ref()))
                .into_any_element()
        } else {
            div()
                .id("flick-detached-plugin-name")
                // 文字块占满标题栏高度并垂直居中，避免随标题栏高度变化而上浮。
                .h(px(title_bar_h))
                .flex()
                .items_center()
                .max_w(px(160.0))
                .flex_none()
                .truncate()
                .child(
                    Label::new(plugin_name.clone().unwrap_or_default())
                        // 与搜索输入框的 Large 字号保持一致。
                        .text_size(px(16.0)),
                )
                .into_any_element()
        };
        titlebar = titlebar.child(leading);
        if let Some(row) = search_row {
            titlebar = titlebar.child(div().flex_1().child(row));
        } else {
            titlebar = titlebar.child(div().flex_1());
        }
        let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
        let hovered_kind = self.control_hover;
        macro_rules! button {
            ($id:literal, $kind:expr, $fallback:expr) => {{
                let kind: WindowControlKind = $kind;
                let fallback: IconName = $fallback;
                let hovered = hovered_kind == Some(kind);
                // 关闭图标按文字字号 16px 设置；其余按钮沿用 20px。
                let icon_size = if kind == WindowControlKind::Close { 16.0 } else { 20.0 };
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
                    .w(px(28.0))
                    .h(px(28.0))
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
        // 三个按钮各自用 `cx.listener` 捕获需要的窗口/通道，避免把 `self` 塞进
        // `fn(&mut Window)` 函数指针。
        titlebar = titlebar
            .child(
                button!(
                    "flick-detached-minimize",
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
                    "flick-detached-zoom",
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
        let close_tx = self.close_tx.clone();
        let surface_tx = self.surface_tx.clone();
        let session_id = self.session_id;
        titlebar = titlebar.child(
            button!(
                "flick-detached-close",
                WindowControlKind::Close,
                IconName::WindowClose
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    let _ = surface_tx.send(UiToHost::SurfaceClosed { session_id });
                    let _ = close_tx.send(window.window_handle());
                }),
            ),
        );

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
            .child(titlebar);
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
        DETACHED_MAX_HEIGHT, DETACHED_MIN_HEIGHT, DETACHED_PAD_V, DETACHED_TITLEBAR_HEIGHT,
        DETACHED_WIDTH, cascade_offset, detached_bounds, detached_size, surface_style,
    };
    use crate::theme::ThemeMode;

    fn theme(mode: ThemeMode) -> flick_domain::theme::ThemeSnapshot {
        flick_domain::theme::ThemeSnapshot::builtin(mode.into())
    }
    use flick_domain::{SURFACE_SCHEMA_VERSION, SurfaceContent, SurfaceNode};
    use flick_ui::style::SurfaceStyle;
    use flick_ui::style::estimate_height;

    #[test]
    fn detached_payload_round_trip_keeps_surface_id() {
        let payload = crate::app::DetachPayload {
            session_id: None,
            content: SurfaceContent {
                schema_version: SURFACE_SCHEMA_VERSION,
                title: None,
                body: Vec::new(),
            },
            needs_search: false,
            search_placeholder: None,
            plugin_id: Some("demo".into()),
            surface_id: "page".into(),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
        };
        assert_eq!(payload.surface_id, "page");
    }

    /// 1366x768 显示器：`(x, y, w, h)`。
    const DISPLAY_1366X768: (f32, f32, f32, f32) = (0.0, 0.0, 1366.0, 768.0);

    fn content(nodes: Vec<SurfaceNode>) -> SurfaceContent {
        SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: None,
            body: nodes,
        }
    }

    #[test]
    fn detached_size_always_includes_titlebar() {
        let style = surface_style(&theme(ThemeMode::Dark));
        let content = SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: None,
            body: vec![SurfaceNode::Text {
                id: None,
                text: "x".into(),
                muted: false,
            }],
        };
        let (_, with_search) = detached_size(&content, &style, true);
        let (_, without_search) = detached_size(&content, &style, false);
        let content_h = estimate_height(&content, &style) + DETACHED_PAD_V * 2.0;
        assert_eq!(
            with_search,
            (content_h + crate::PANEL_INPUT_HEIGHT).clamp(DETACHED_MIN_HEIGHT, DETACHED_MAX_HEIGHT)
        );
        assert_eq!(
            without_search,
            (content_h + DETACHED_TITLEBAR_HEIGHT).clamp(DETACHED_MIN_HEIGHT, DETACHED_MAX_HEIGHT)
        );
    }

    #[test]
    fn detached_size_clamps_to_min_and_max() {
        let style = SurfaceStyle::default();
        let (w, h) = detached_size(&content(vec![]), &style, false);
        assert_eq!(w, DETACHED_WIDTH);
        assert_eq!(h, DETACHED_MIN_HEIGHT);

        let many: Vec<SurfaceNode> = (0..200)
            .map(|i| SurfaceNode::Text {
                id: None,
                text: format!("line {i}"),
                muted: false,
            })
            .collect();
        let (_w, h2) = detached_size(&content(many), &style, false);
        assert_eq!(h2, DETACHED_MAX_HEIGHT);
    }

    fn medium_content() -> SurfaceContent {
        let nodes: Vec<SurfaceNode> = (0..10)
            .map(|i| SurfaceNode::Text {
                id: None,
                text: format!("line {i}"),
                muted: false,
            })
            .collect();
        content(nodes)
    }

    #[test]
    fn detached_size_search_row_replaces_titlebar_height() {
        let style = SurfaceStyle::default();
        let c = medium_content();
        let (_, without) = detached_size(&c, &style, false);
        let (_, with) = detached_size(&c, &style, true);
        assert!(without > DETACHED_MIN_HEIGHT && without < DETACHED_MAX_HEIGHT);
        assert_eq!(
            with,
            without + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
    }

    /// 正常（小）内容 + index 0：窗口居中、`y = oy + 208`，不应被改动。
    #[test]
    fn detached_bounds_normal_case_stays_put() {
        let one = vec![SurfaceNode::Heading {
            id: None,
            text: "系统信息".into(),
        }];
        let (x, y, w, h) = detached_bounds(
            &content(one),
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
        );
        assert_eq!(w, DETACHED_WIDTH);
        assert_eq!(h, DETACHED_MIN_HEIGHT); // 小内容被夹到最小高度
        // 水平居中：(1366 - 666) / 2 = 350。
        assert_eq!(x, (1366.0 - DETACHED_WIDTH) / 2.0);
        // y = 0 + PANEL_TOP_MARGIN + PANEL_INPUT_HEIGHT + 24，未越界，保留基准。
        assert_eq!(
            y,
            crate::PANEL_TOP_MARGIN + crate::PANEL_INPUT_HEIGHT + 24.0
        );
    }

    /// 超高内容在 1366x768 上：高度与 y 被夹取，窗口整体落在屏内（y + h <= 屏高）。
    #[test]
    fn detached_bounds_tall_content_clamps_y_and_height_to_fit() {
        let many: Vec<SurfaceNode> = (0..200)
            .map(|i| SurfaceNode::Text {
                id: None,
                text: format!("line {i}"),
                muted: false,
            })
            .collect();
        let (x, y, w, h) = detached_bounds(
            &content(many),
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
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
            detached_bounds(&content(vec![]), &theme(ThemeMode::Dark), display, 7, false);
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

    #[test]
    fn detached_bounds_search_row_replaces_titlebar_height() {
        let without = detached_bounds(
            &medium_content(),
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            false,
        );
        let with = detached_bounds(
            &medium_content(),
            &theme(ThemeMode::Dark),
            DISPLAY_1366X768,
            0,
            true,
        );
        assert_eq!(
            with.3,
            without.3 + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
        assert_eq!(with.2, DETACHED_WIDTH);
    }
}
