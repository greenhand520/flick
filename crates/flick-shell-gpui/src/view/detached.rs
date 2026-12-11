//! Ctrl+D 分离出来的 Surface 独立窗口视图。
//!
//! 内容为原生 Surface 视图；不订阅 daemon 事件、不跟随后续搜索。
//! 窗口的创建与销毁由 `lib.rs` 的应用级事件泵统一管理：本视图只负责渲染，并在
//! Esc 时通过 `close_tx` 请求泵在窗口更新帧之外 `remove_window`。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::{SurfacePosition, SurfaceSessionId, UiToHost, WindowControlStyle};
use flick_ui::col;
use flick_ui::footer::FooterSlot;
use flick_ui::native::{
    FooterSlotFn, NativeSurface, NativeSurfaceHost, NativeSurfaceInit, NativeSurfaceRegistry,
    SurfaceSearchEvent,
};
use flick_ui::style::SurfaceStyle;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::label::Label;

use super::CloseDetached;
use crate::panel::plugin_icon_bytes;
use crate::theme;
use crate::view::title_bar::{SearchSlot, TitleBar, TitleBarActions, TitleIcon};
use crate::window_controls;
use gpui_kit::*;
use tokio::sync::mpsc;

/// 独立窗口可请求的最大边长。
///
/// 取**光标所在显示器**的逻辑尺寸（探测失败退回主屏，再失败用 1920×1080）：
/// 插件按自身内容算出的尺寸再大，也不该超过它实际显示的那块屏。
pub(crate) fn max_surface_side() -> (f32, f32) {
    let screen = crate::screen();
    let monitor = screen
        .pointer_monitor()
        .or_else(|| screen.primary_monitor());
    match monitor {
        Some(monitor) => (monitor.width as f32, monitor.height as f32),
        None => (1920.0, 1080.0),
    }
}

/// 独立窗口逻辑宽度（与搜索面板一致，统一取 `theme::PANEL_WIDTH`）。
pub const DETACHED_WIDTH: f32 = theme::PANEL_WIDTH;
/// 卡片下内边距。上边距为 0：顶栏自带上下留白，见 `Render` 里的说明。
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

/// 独立窗口最小边长；宽高都不得小于它（与内嵌面板共用同一常量）。
pub const DETACHED_MIN_SIDE: f32 = flick_domain::SURFACE_MIN_SIDE;

/// 内嵌面板里 Surface 内容区的默认高度：窗口上限扣掉搜索行、间距与上下留白。
///
/// 独立窗口的**默认**高度也以它为准，所以屏幕够高时没声明尺寸的 Surface 换壳后
/// 看起来一样高（只多一条顶栏）。两边一律不保证等高：内嵌受「屏高 - 顶部留白 -
/// 安全区」约束，独立窗口是顶层窗口、上限取整屏高度再压到这份预算。
fn embedded_content_budget(m: &theme::Metrics) -> f32 {
    (m.panel_max_height - m.input_height - m.content_gap - m.padding_bottom - m.padding_h).max(0.0)
}

/// 独立窗口顶栏高度：有搜索框时就是搜索行，否则是标题栏。
pub fn title_bar_height(needs_search: bool) -> f32 {
    if needs_search {
        crate::PANEL_INPUT_HEIGHT
    } else {
        DETACHED_TITLEBAR_HEIGHT
    }
}

/// 独立窗口里「内容区之外」的高度：顶栏 + 下内边距 + （底栏间隔 + 底栏）。
///
/// `detached_size` 把内容区高度加上它才是整窗高度；`detached_bounds` 与
/// 插件的 `resize` 请求反过来用它把「内容区坐标」换算成「窗口坐标」。
///
/// 底栏在这里被算成「间隔 + 底栏」一整块：`footer_reserve_height`。
pub fn detached_chrome_height(needs_search: bool, footer: bool) -> f32 {
    let title_h = title_bar_height(needs_search);
    title_h + DETACHED_PAD_V + footer_reserve_height(footer)
}

/// 底栏连同其上方间隔占的高度；`footer` 为 false 时为 0。
///
/// 与内嵌面板的 `panel::layout::footer_height` 同口径：内容区与底栏之间的
/// `padding_bottom` 透明间隔属于底栏那一块，不占内容预算。
pub fn footer_reserve_height(footer: bool) -> f32 {
    let metrics = theme::Metrics::default();
    if footer {
        metrics.padding_bottom + metrics.footer_height
    } else {
        0.0
    }
}

/// 由是否有搜索框与插件声明的几何计算独立窗口尺寸 `(宽, 高)`。
///
/// 上界由目标显示器尺寸决定（`screen_w` / `screen_h`），下界统一为
/// [`DETACHED_MIN_SIDE`]——插件给出负数或极小值也不会退化成不可用窗口。
///
/// 插件声明的尺寸与内嵌形态一样**只描述内容区**：独立窗口在它之外再加顶栏、
/// 下内边距和底栏。两种形态**不保证等高**——内嵌受「屏高 - 顶部留白 - 安全区」
/// 约束，独立窗口是顶层窗口、不必给搜索面板让位；这里再把上限压到内嵌的默认
/// 内容预算，避免独立窗口比内嵌默认形态还高一大截。
pub fn detached_size(
    needs_search: bool,
    geometry: Option<SurfacePosition>,
    footer: bool,
    screen_w: f32,
    screen_h: f32,
) -> (f32, f32) {
    let metrics = theme::Metrics::default();
    let footer_h = footer_reserve_height(footer);
    let chrome = detached_chrome_height(needs_search, footer);
    let content_budget = embedded_content_budget(&metrics);
    // 独立窗口的标题栏不占内容预算，整窗 = 内容区 + 顶栏 + 下留白 + 底栏：
    // 580 = 520 + 44 + 16。
    let default_h = chrome + content_budget;

    // 上界不能低于下界，否则 `clamp` 会 panic。
    let max_w = screen_w.max(DETACHED_MIN_SIDE);
    let max_h = screen_h.max(DETACHED_MIN_SIDE);
    // 独立窗口是顶层窗口，不必给下方的搜索面板让位，所以上限直接取整屏高度减去
    // 窗口开销；再与内嵌的内容预算取小，独立窗口不会比内嵌的默认内容区更高。
    // 两种形态不保证声明尺寸等高——内嵌受「屏高 - 顶部留白 - 安全区」约束。
    let content_cap = (max_h - (chrome - footer_h)).max(0.0).min(content_budget);
    // 声明尺寸描述内容区，所以先夹内容区再加窗口开销——直接夹整窗会把
    // 顶栏与内边距从插件要的内容区里扣掉（与内嵌形态的夹取口径也一致）。
    let (w, h) = match geometry.and_then(SurfacePosition::size) {
        Some(size) => (size.width, chrome + size.height.max(0.0).min(content_cap)),
        None => (DETACHED_WIDTH, default_h.min(chrome + content_cap)),
    };
    let (fw, fh) = (
        w.clamp(DETACHED_MIN_SIDE, max_w),
        h.clamp(DETACHED_MIN_SIDE, max_h),
    );
    (fw, fh)
}

/// 计算独立窗口在目标显示器内的最终 bounds `(x, y, w, h)`。
///
/// `display` 是**已解析好的目标显示器**矩形。选屏由调用方按
/// [`SurfacePosition`] 的显示器原点决定。
///
/// 位置规则：
/// - [`SurfacePosition::Cursor`]：声明的**内容区**左上角贴住 `cursor`（再叠加
///   声明的偏移），窗口顶边因此要上移顶栏与内边距那一段；拿不到光标时退回该屏居中。
/// - [`SurfacePosition::CursorMonitor`] / [`SurfacePosition::PrimaryMonitor`]：
///   居中于 `display`，再叠加 `cascade_offset(index)` 错开同屏多窗口。
///
/// Wayland 客户端无法直接指定窗口坐标，插件想挪动窗口只能靠「选哪块屏 + 屏内
/// 偏移」表达；无论哪种模式，最终都逐轴夹进显示器，保证窗口完整可见。
pub fn detached_bounds(
    display: (f32, f32, f32, f32),
    cursor: Option<(f32, f32)>,
    index: usize,
    needs_search: bool,
    geometry: Option<SurfacePosition>,
    footer: bool,
) -> (f32, f32, f32, f32) {
    let (ox, oy, screen_w, screen_h) = display;
    let (w, h) = detached_size(needs_search, geometry, footer, screen_w, screen_h);

    let (dx, dy) = geometry
        .and_then(SurfacePosition::cursor_offset)
        .unwrap_or((0.0, 0.0));

    // 默认（未声明几何）与 `SurfacePosition::CursorMonitor` 同为「屏内居中」，
    // 只有显式写 `Cursor` 才贴光标；拿不到光标时同样退回居中。
    let at_cursor = matches!(geometry, Some(SurfacePosition::Cursor(..)));
    // 光标定位对齐的是内容区（块首的左上角），窗口顶边在它上方只有顶栏
    // （上内边距为 0）——底栏挂在内容区下面，不参与上移。
    let above = title_bar_height(needs_search);
    let (base_x, base_y) = match (at_cursor, cursor) {
        (true, Some((cx, cy))) => (cx + dx, cy + dy - above),
        _ => {
            let (cx, cy) = cascade_offset(index);
            (
                ox + (screen_w - w) / 2.0 + dx + cx,
                oy + (screen_h - h) / 2.0 + dy + cy,
            )
        }
    };

    // 夹取到 `[lo, hi]`；若可用区间为负（显示器比窗口还小），退化为贴住 lo。
    let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.max(lo).min(hi) };
    (
        clamp(base_x, ox, ox + screen_w - w),
        clamp(base_y, oy, oy + screen_h - h),
        w,
        h,
    )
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
    /// 打开 Surface 的参数，顶栏用于读取 [`flick_domain::SURFACE_TITLE_PARAM`] 与
    /// [`flick_domain::PLUGIN_ICON_PARAM`]。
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
    /// 搜索框当前文本；用于判定「清空」与避免重复投递。
    search_text: String,
    /// 搜索框订阅句柄，随视图存活。
    _widget_subs: Vec<Subscription>,
    /// 回送控件/搜索/关闭事件到宿主运行时。
    surface_tx: mpsc::UnboundedSender<UiToHost>,
    /// 请求应用级泵销毁本窗口。
    close_tx: mpsc::UnboundedSender<AnyWindowHandle>,
    /// 交互失败的错误提示（红色文本）。
    error: Option<String>,
    /// Surface 声明的底栏开关；`false` 时整个底栏不渲染。
    footer: bool,
    /// 底栏三格内容；插件经 `NativeSurfaceHost` 推送。
    footer_content: flick_ui::footer::SurfaceFooter,
    /// 视图弱引用，供插件回调（可能在 `render` 内）推迟改写底栏状态。
    ///
    /// 底栏回调闭包与 `native` 同寿命：两者都在视图构造时建立，`native`
    /// 之后不再替换，所以闭包自己持有的克隆已经够用，字段只是保留这份
    /// 引用关系（与 `PanelView::weak_self` 对齐）。**不要在别处读它**——
    /// 加了 `#[allow(dead_code)]` 就是在提醒这一点。
    #[allow(dead_code)]
    weak_self: WeakEntity<Self>,
}

impl DetachedSurfaceView {
    /// 把搜索框事件投递给当前原生 Surface；未注册回调的 Surface 忽略。
    ///
    /// 独立窗口里搜索框只服务插件（宿主不做动作搜索），所以这里无需返回值：
    /// 没有插件接手的事件直接丢弃。
    fn dispatch_search(&mut self, event: SurfaceSearchEvent<'_>, cx: &mut App) {
        let Some(native) = self.native.as_ref() else {
            return;
        };
        if let Some(handler) = native.search.as_ref() {
            handler(cx, event);
        }
    }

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
        plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
        footer: bool,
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
                        this.dispatch_search(SurfaceSearchEvent::Changed { text: &text }, cx);
                        if text.is_empty() && !this.search_text.is_empty() {
                            this.dispatch_search(SurfaceSearchEvent::Cleared, cx);
                        }
                        this.search_text = text;
                    }
                    InputEvent::PressEnter { .. } => {
                        this.dispatch_search(SurfaceSearchEvent::Submitted { text: &text }, cx);
                    }
                    _ => {}
                }
            });
            widget_subs.push(sub);
            Some(input)
        } else {
            None
        };

        // 占位文字回调要更新上面的搜索输入框，独立窗口的句柄在这里一并捕获。
        // 新视图创建后先补一条当前文本，插件无需自己保存初值。
        let search_text = search_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let input_for_placeholder = search_input.clone();
        let window_handle = window.window_handle();
        // 三格写回本视图：插件可能在 `render` 内调用，同样推迟到本轮 effect
        // 再改状态并重绘。未声明 `footer` 的 Surface 收不到任何一格——写入
        // 直接丢弃，和 `flick-ui` 里 `NativeSurfaceHost` 的契约一致。
        let weak_self = cx.entity().downgrade();
        let slot = |pick: fn(&mut flick_ui::footer::SurfaceFooter) -> &mut Option<FooterSlot>| {
            let weak = weak_self.clone();
            let host: FooterSlotFn = Rc::new(move |cx, value| {
                if !footer {
                    tracing::debug!(
                        target: "flick::surface",
                        "丢弃底栏写入：该 Surface 未声明 footer"
                    );
                    return;
                }
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        *pick(&mut this.footer_content) = value;
                        cx.notify();
                    });
                });
            });
            host
        };

        let native = plugin_id.as_deref().and_then(|plugin_id| {
            native_surfaces
                .lookup(plugin_id, &surface_id)
                .map(|factory| {
                    let host_session = Some(session_id);
                    let surface_tx_close = surface_tx.clone();
                    let surface_tx_nav = surface_tx.clone();
                    let surface_tx_back = surface_tx.clone();
                    let surface_tx_notice = surface_tx.clone();
                    // 独立窗口的尺寸请求直接改窗口大小；夹取交给 gpui 的平台层，
                    // 这里只做「不为负、不小于 200」的兜底。请求的尺寸和
                    // `detached_size` 的声明值一样只描述内容区，窗口自身开销
                    // （顶栏、内边距、底栏）由 `detached_chrome_height` 补上。
                    let resize_handle = window.window_handle();
                    let resize_chrome = detached_chrome_height(needs_search, footer);
                    let resize_footer = footer_reserve_height(footer);
                    let resize_budget = embedded_content_budget(&theme::Metrics::default());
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
                        resize: Rc::new(move |cx, position, size| {
                            if position.is_some() {
                                // Wayland 没有「客户端指定 toplevel 坐标」的协议，
                                // 位置请求在独立窗口形态下无从落实，只能记日志。
                                tracing::debug!(
                                    ?position,
                                    "独立 Surface 窗口无法应用位置请求（Wayland 限制）"
                                );
                            }
                            let Some((width, height)) = size else {
                                return;
                            };
                            let (max_w, max_h) = max_surface_side();
                            let clamped = flick_domain::SurfaceSize::new(width, height).clamp(
                                flick_domain::SurfaceSize::new(
                                    flick_domain::SURFACE_MIN_SIDE,
                                    flick_domain::SURFACE_MIN_SIDE,
                                ),
                                flick_domain::SurfaceSize::new(max_w, max_h),
                            );
                            // 与 `detached_size` 同一口径：请求值描述内容区，先按内嵌
                            // 默认内容预算与屏幕可用高度夹取，再加窗口开销，否则窗口
                            // 顶住屏高时内容区会被扣掉一整个顶栏与内边距。不夹预算的话
                            // 运行时请求会比注册时声明更高，插件无从推断。
                            let resize_cap = (max_h - (resize_chrome - resize_footer))
                                .max(0.0)
                                .min(resize_budget);
                            let window_h = (clamped.height.min(resize_cap) + resize_chrome)
                                .clamp(DETACHED_MIN_SIDE, max_h);
                            // 插件可能在自身 `render` 内请求尺寸，此时窗口正被借用；
                            // 推迟到本轮 effect 再调 `resize`，否则 `update_window`
                            // 只会拿到 "window not found" 而静默失败。
                            cx.defer(move |cx| {
                                let _ = cx.update_window(resize_handle, |_, window, _| {
                                    window.resize(gpui_kit::size(px(clamped.width), px(window_h)));
                                });
                            });
                        }),
                        notice: Rc::new(move |cx, message| {
                            // 插件只要发通知，真正的投递方是守护进程；这里只把文本
                            // 转成命令，同样推迟到本轮 effect，避免借用窗口时重入。
                            let tx = surface_tx_notice.clone();
                            let message = message.to_string();
                            cx.defer(move |_cx| {
                                let _ = tx.send(UiToHost::Notice { message });
                            });
                        }),
                        set_search_text: {
                            let input = input_for_placeholder.clone();
                            Rc::new(move |cx, text| {
                                let input = input.clone();
                                let text = text.to_string();
                                // `set_value` 不触发 `InputEvent::Change`，所以这次
                                // 程序化回填不会再回调插件，不会互相驱动。
                                cx.defer(move |cx| {
                                    let _ = cx.update_window(window_handle, |_, window, cx| {
                                        if let Some(input) = input.as_ref() {
                                            input.update(cx, |state, cx| {
                                                state.set_value(text, window, cx);
                                            });
                                        }
                                    });
                                });
                            })
                        },
                        set_search_placeholder: Rc::new(move |cx, placeholder| {
                            // 占位文字落到本窗口的搜索输入框；插件可能在
                            // `render` 内调用，推迟到本轮 effect 再写，避免
                            // 借用窗口时重入。
                            let input = input_for_placeholder.clone();
                            let placeholder = placeholder.to_string();
                            cx.defer(move |cx| {
                                let _ = cx.update_window(window_handle, |_, window, cx| {
                                    if let Some(input) = input.as_ref() {
                                        input.update(cx, |state, cx| {
                                            state.set_placeholder(placeholder, window, cx);
                                        });
                                    }
                                });
                            });
                        }),
                        set_status: slot(|footer| &mut footer.status),
                        set_message: slot(|footer| &mut footer.message),
                        set_hint: slot(|footer| &mut footer.hint),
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
                        host,
                        data: plugin_data.clone(),
                    };
                    factory.create(init, cx)
                })
        });

        let mut view = Self {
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
            search_text: search_text.clone(),
            _widget_subs: widget_subs,
            surface_tx,
            close_tx,
            error: None,
            footer,
            footer_content: flick_ui::footer::SurfaceFooter::default(),
            weak_self,
        };
        // 新视图接上搜索框后先补一条 `Changed`：插件不必自己保存初始文本。
        if view.native.is_some() {
            view.dispatch_search(SurfaceSearchEvent::Changed { text: &search_text }, cx);
        }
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
            if let Some(apply) = native.apply_theme.as_ref() {
                apply(cx, &self.theme, &style);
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
        let plugin_icon = self.params.get(flick_domain::PLUGIN_ICON_PARAM).cloned();
        let surface_title = self.params.get(flick_domain::SURFACE_TITLE_PARAM).cloned();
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
            .title(surface_title.unwrap_or_default())
            .search(search)
            .pad_left(6.0)
            .pad_right(6.0)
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
        // 底栏：只在 Surface 声明 `footer` 时出现，且至少有一格有内容——空着的
        // 底栏会白占一条高度，不如先不画，等插件写入状态再一起出现。
        if self.footer
            && let Some(footer) =
                crate::view::footer::render_footer(&self.footer_content, &ui, &metrics)
        {
            // 插件绘制区与底栏之间留出 `padding_bottom`，与内嵌面板一致。
            panel = panel
                .child(div().w_full().flex_none().h(px(metrics.padding_bottom)))
                .child(footer);
        }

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
        DETACHED_MIN_SIDE, DETACHED_PAD_V, DETACHED_TITLEBAR_HEIGHT, DETACHED_WIDTH,
        cascade_offset, detached_bounds, detached_chrome_height, detached_size,
        embedded_content_budget, footer_reserve_height,
    };
    use flick_domain::SurfacePosition;

    use crate::panel::DetachPayload;
    use crate::theme;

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
            footer: false,
        };
        assert_eq!(payload.surface_id, "page");
    }

    /// 声明底栏的 Surface：独立窗口与内嵌形态一样多出底栏那一条。
    #[test]
    fn detached_size_adds_footer_height() {
        let footer_h = footer_reserve_height(true);
        assert_eq!(
            footer_h,
            theme::Metrics::default().padding_bottom + theme::Metrics::default().footer_height,
            "底栏那一块 = 与内容区之间的间隔 + 底栏本身"
        );
        // 未声明尺寸：直接补一条底栏。
        let (_, plain) = detached_size(false, None, false, 4096.0, 2160.0);
        let (_, with_footer) = detached_size(false, None, true, 4096.0, 2160.0);
        assert_eq!(with_footer - plain, footer_h);

        // 声明尺寸描述的是内容区，底栏同样要补，且两种形态给的底栏一致。
        let declared = SurfacePosition::sized(520.0, 300.0);
        let (_, plain) = detached_size(false, Some(declared), false, 4096.0, 2160.0);
        let (_, with_footer) = detached_size(false, Some(declared), true, 4096.0, 2160.0);
        assert_eq!(with_footer - plain, footer_h);
        assert_eq!(
            plain,
            DETACHED_TITLEBAR_HEIGHT + 300.0 + DETACHED_PAD_V,
            "声明尺寸是内容区，窗口还要加顶栏与内边距"
        );
    }

    /// 未声明底栏的 Surface 在极小屏上也只被夹到屏高，不会因为底栏多占一条。
    #[test]
    fn detached_size_without_footer_fits_short_screen() {
        let (_, h) = detached_size(false, None, false, 4096.0, 500.0);
        assert_eq!(h, 500.0);
        let (_, h) = detached_size(false, None, true, 4096.0, 500.0);
        assert_eq!(h, 500.0, "屏幕装不下时整体夹进屏内，底栏不例外");
    }

    /// 与内嵌形态对齐：同一份声明尺寸，独立窗口的内容区不多不少。
    #[test]
    fn detached_declared_size_keeps_content_height() {
        let m = theme::Metrics::default();
        let (_, h) = detached_size(
            false,
            Some(SurfacePosition::sized(520.0, 300.0)),
            true,
            4096.0,
            2160.0,
        );
        let content = h - DETACHED_TITLEBAR_HEIGHT - DETACHED_PAD_V - footer_reserve_height(true);
        assert_eq!(content, 300.0, "底栏那一块 = 间隔 {} + 底栏 {}", m.padding_bottom, m.footer_height);
    }

    /// 1366x768 显示器：`(x, y, w, h)`。
    const DISPLAY_1366X768: (f32, f32, f32, f32) = (0.0, 0.0, 1366.0, 768.0);

    #[test]
    fn detached_size_always_includes_titlebar() {
        let (_, with_search) = detached_size(true, None, false, 1366.0, 768.0);
        let (_, without_search) = detached_size(false, None, false, 1366.0, 768.0);
        assert_eq!(
            with_search,
            without_search + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
    }

    /// 声明尺寸超过屏幕时，被夹的是内容区，顶栏与内边距不能从内容区里扣。
    /// 768 屏：内容区上限 = 768 - (44 + 32 + footer)。
    #[test]
    fn detached_declared_size_clamps_content_not_window() {
        let huge = SurfacePosition::sized(5000.0, 5000.0);
        let (w, h) = detached_size(false, Some(huge), false, 1366.0, 768.0);
        // 内容区按内嵌那份预算封顶（520），整窗 = 520 + 顶栏 44 + 下留白 16。
        assert_eq!((w, h), (1366.0, 580.0));
        assert_eq!(h - detached_chrome_height(false, false), 520.0);

        let (_, h) = detached_size(false, Some(huge), true, 1366.0, 768.0);
        // 底栏那一块 36（间隔 12 + 底栏 24）：内容区 520 + 顶栏 44 + 下留白 16 + 36。
        assert_eq!(h, 616.0);
        assert_eq!(h - detached_chrome_height(false, true), 520.0);
    }

    /// 声明尺寸在屏内放得下时，整窗 = 内容区 + 窗口开销。
    #[test]
    fn detached_declared_size_adds_chrome_exactly() {
        let geometry = SurfacePosition::sized(520.0, 300.0);
        let (_, h) = detached_size(false, Some(geometry), false, 1366.0, 768.0);
        assert_eq!(h, 44.0 + 300.0 + 16.0);
        // 有搜索框时顶栏用 `PANEL_INPUT_HEIGHT`(64)，底栏那一块再加 36。
        let (_, h) = detached_size(true, Some(geometry), true, 1366.0, 768.0);
        assert_eq!(
            h,
            crate::PANEL_INPUT_HEIGHT + 300.0 + 16.0 + footer_reserve_height(true)
        );
    }

    /// 未声明几何时，独立窗口的内容区与内嵌面板的默认内容区等值
    /// （600 - 48 - 8 - 12 - 12 = 520），换壳不会突然变矮或变高。
    #[test]
    fn detached_size_matches_embedded_content_height() {
        // 声明尺寸时两边不保证等高（见 `detached_content_stays_within_embedded_bounds`）。
        let embedded_content = 520.0;
        for footer in [false, true] {
            // 屏幕足够大，窗口不会被夹取，比较才是纯几何。
            let (_, detached) = detached_size(false, None, footer, 4096.0, 4096.0);
            // 两种形态的内容区都固定 520，与底栏无关。
            let detached_content = detached - detached_chrome_height(false, footer);
            assert_eq!(detached_content, embedded_content, "footer={footer}");
            assert_eq!(detached_content, 520.0, "footer={footer}");
        }
    }

    /// 换壳不越界：独立窗口的内容区既不小于内嵌声明值（不被窗口开销吃掉），
    /// 也不超过内嵌的默认内容预算。
    ///
    /// 两边**不保证严格等高**：内嵌受「屏高 - 顶部留白 - 安全区」约束，独立窗口
    /// 是顶层窗口、不必给搜索面板让位。左边走真实的内嵌路径而非自证公式。
    #[test]
    fn detached_content_stays_within_embedded_bounds() {
        use crate::panel::tests::state;
        use crate::panel::{ViewportLimit, desired_size_within};
        let m = crate::theme::Metrics::default();
        let viewport_h = 756.0;
        let budget = embedded_content_budget(&m);
        assert_eq!(budget, 520.0, "内嵌默认内容区预算");

        for declared_h in [232.0, 400.0, 520.0, 700.0] {
            for footer in [false, true] {
                let mut s = state();
                s.panel.restore_surface(
                    flick_domain::SurfaceOpen {
                        surface_id: "page".into(),
                        session_id: flick_domain::SurfaceSessionId::new(),
                        needs_search: false,
                        plugin_id: None,
                        params: std::collections::BTreeMap::new(),
                        from_plugin_id: None,
                        from_surface_id: None,
                        search_placeholder: None,
                        geometry: Some(SurfacePosition::sized(600.0, declared_h)),
                        footer,
                    },
                    String::new(),
                    false,
                    std::time::Instant::now(),
                );
                let (_, embedded_window) = desired_size_within(
                    &s,
                    &m,
                    Some(ViewportLimit {
                        width: 1920.0,
                        height: viewport_h,
                    }),
                );
                let footer_h = footer_reserve_height(footer);
                let embedded_content = embedded_window - footer_h;

                let (_, detached_window) = detached_size(
                    false,
                    Some(SurfacePosition::sized(600.0, declared_h)),
                    footer,
                    1920.0,
                    viewport_h,
                );
                let detached_content = detached_window - detached_chrome_height(false, footer);

                // 声明值没被窗口开销吃掉：独立窗口内容区不小于它（受预算封顶）。
                let expected = declared_h.min(budget);
                assert_eq!(
                    detached_content, expected,
                    "declared_h={declared_h} footer={footer}"
                );
                // 屏够大时内嵌不夹声明值，两边取值相同；屏矮时内嵌被压得更低，
                // 独立窗口更高——正是「不保证等高、只保证不越界」的预期表现。
                if declared_h <= viewport_h {
                    assert_eq!(
                        embedded_content, declared_h,
                        "内嵌在够大的屏上应原样采用声明值"
                    );
                }
                assert!(
                    detached_content <= budget,
                    "独立窗口内容区不超过内嵌默认预算：{detached_content} > {budget}"
                );
            }
        }
    }

    #[test]
    fn detached_size_uses_defaults_without_geometry() {
        let (w, h) = detached_size(false, None, false, 1366.0, 768.0);
        assert_eq!(w, DETACHED_WIDTH);
        assert!((DETACHED_MIN_SIDE..=768.0).contains(&h));
    }

    /// 尺寸上下界都跟着显示器走：小屏夹进屏内，超大声明值也不超过屏。
    #[test]
    fn detached_size_clamps_to_min_side_and_screen() {
        let huge = SurfacePosition::sized(5000.0, 5000.0);
        let (w, h) = detached_size(false, Some(huge), false, 1366.0, 768.0);
        // 宽度夹到屏宽，高度夹到内嵌内容预算（520）——不会撑满整屏。
        assert_eq!((w, h), (1366.0, 580.0));

        // 显示器比下界还小时，结果是下界本身（`clamp` 不会 panic）。
        let (w, h) = detached_size(false, None, false, 100.0, 100.0);
        assert_eq!((w, h), (DETACHED_MIN_SIDE, DETACHED_MIN_SIDE));
    }

    /// 未声明位置：居中于给定显示器（`CursorMonitor` 是默认）。
    #[test]
    fn detached_bounds_centers_on_display_by_default() {
        let (x, y, w, h) =
            detached_bounds(DISPLAY_1366X768, Some((10.0, 10.0)), 0, false, None, false);
        assert_eq!(w, DETACHED_WIDTH);
        assert_eq!(x, (1366.0 - w) / 2.0);
        assert_eq!(y, (768.0 - h) / 2.0);
    }

    /// 光标位置：内容区左上角贴光标，越界时夹进屏内。
    #[test]
    fn detached_bounds_follows_cursor_when_requested() {
        let at_cursor = SurfacePosition::Cursor(Some((12.0, 8.0)), Some((520.0, 300.0)));
        let (x, y, w, h) = detached_bounds(
            DISPLAY_1366X768,
            Some((100.0, 200.0)),
            0,
            false,
            Some(at_cursor),
            false,
        );
        // 声明的 300 是内容区，窗口另外加上顶栏与下内边距。
        let declared_h = DETACHED_TITLEBAR_HEIGHT + 300.0 + DETACHED_PAD_V;
        assert_eq!((w, h), (520.0, declared_h));
        // 对齐光标的是内容区（块首）左上角：窗口顶边还要上移顶栏。
        let chrome = detached_chrome_height(false, false);
        // 屏内放得下：内容区原点正好落在光标 + 声明偏移上。
        assert_eq!((x, y), (112.0, 208.0 - chrome + DETACHED_PAD_V));
        assert_eq!(y + chrome - DETACHED_PAD_V, 208.0);
        // 内容区高 300，窗口底边是 208 + 300 + 内边距 + 底栏，没有越界。
        assert!(y + declared_h <= 768.0);

        // 靠近右下角：窗口被夹回屏内，不会越界。
        let (x, y, ..) = detached_bounds(
            DISPLAY_1366X768,
            Some((1300.0, 700.0)),
            0,
            false,
            Some(at_cursor),
            false,
        );
        assert!(x + w <= 1366.0 && y + h <= 768.0);
    }

    /// 光标定位对齐的是内容区：有无底栏时内容区都落在同一处，窗口顶边随开销上移。
    #[test]
    fn detached_cursor_keeps_content_at_cursor_with_footer() {
        let at_cursor = SurfacePosition::Cursor(None, None);
        // 屏中央附近，两种形态都不会被夹取。
        let cursor = Some((300.0, 150.0));
        let (_, y_plain, _, h_plain) =
            detached_bounds(DISPLAY_1366X768, cursor, 0, false, Some(at_cursor), false);
        let (_, y_footer, _, h_footer) =
            detached_bounds(DISPLAY_1366X768, cursor, 0, false, Some(at_cursor), true);
        // 内容区扎根光标：窗口顶边 = 光标 - 顶栏 44（上内边距为 0）。
        assert_eq!(y_plain, 150.0 - 44.0);
        assert_eq!(y_footer, 150.0 - 44.0);
        // 底栏挂在内容区下面：窗口顶边不动，底边往下多出底栏那一块（间隔 + 底栏）。
        assert_eq!(y_plain, y_footer);
        assert_eq!(h_footer - h_plain, footer_reserve_height(true));
        assert_eq!(
            y_footer + h_footer - (y_plain + h_plain),
            footer_reserve_height(true)
        );
    }

    /// 默认尺寸与 chrome 逐项对齐：内容区 520，顶栏 44（搜索行 64），下内边距 16，底栏那一块 36。
    #[test]
    fn detached_chrome_height_matches_default_size() {
        let (_, h) = detached_size(false, None, false, 1366.0, 768.0);
        // 内容区 520 + 顶栏 44 + 下内边距 16（上边距为 0，见 `Render`）。
        assert_eq!(h, 520.0 + 44.0 + 16.0);
        let (_, h) = detached_size(false, None, true, 1366.0, 768.0);
        // 声明底栏：底栏挂在下面，带底栏时整窗多出「间隔 12 + 底栏 24」。
        assert_eq!(h, 520.0 + 44.0 + 16.0 + footer_reserve_height(true));
        let (_, h) = detached_size(true, None, false, 1366.0, 768.0);
        // 有搜索框时顶栏就是搜索行（`PANEL_INPUT_HEIGHT` = 64）。
        assert_eq!(h, 520.0 + 64.0 + 16.0);
    }

    /// 声明 `Cursor` 但拿不到光标：退回居中，而不是掉到 (0, 0)。
    #[test]
    fn detached_bounds_falls_back_to_center_without_cursor() {
        let at_cursor = SurfacePosition::Cursor(None, None);
        let (x, y, ..) = detached_bounds(DISPLAY_1366X768, None, 0, false, Some(at_cursor), false);
        assert!(x > 0.0 && y > 0.0);
    }

    #[test]
    fn detached_bounds_cascade_near_right_edge_clamps_x() {
        // 800 宽：居中基准 x=(800-666)/2=67，index 7 级联 +168 => 越右缘。
        let display = (0.0f32, 0.0f32, 800.0f32, 600.0f32);
        let (x, y, w, h) = detached_bounds(display, None, 7, false, None, false);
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

    /// 插件声明尺寸：宽按声明值，高按「内容区 + 窗口开销」，低于 200 的夹到 200。
    #[test]
    fn detached_size_honours_declared_geometry() {
        let geometry = SurfacePosition::sized(520.0, 300.0);
        let (w, h) = detached_size(false, Some(geometry), false, 1366.0, 768.0);
        assert_eq!(
            (w, h),
            (520.0, DETACHED_TITLEBAR_HEIGHT + 300.0 + DETACHED_PAD_V)
        );

        let tiny = SurfacePosition::sized(10.0, 10.0);
        let (w, h) = detached_size(false, Some(tiny), false, 1366.0, 768.0);
        assert_eq!((w, h), (DETACHED_MIN_SIDE, DETACHED_MIN_SIDE));
    }

    #[test]
    fn detached_bounds_search_row_replaces_titlebar_height() {
        let without = detached_bounds(DISPLAY_1366X768, None, 0, false, None, false);
        let with = detached_bounds(DISPLAY_1366X768, None, 0, true, None, false);
        assert_eq!(
            with.3,
            without.3 + crate::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
        assert_eq!(with.2, DETACHED_WIDTH);
    }
}
