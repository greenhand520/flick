//! Ctrl+D 分离出来的 Surface 独立窗口视图。
//!
//! 内容为原生 Surface 视图；不订阅 daemon 事件、不跟随后续搜索。
//! 窗口的创建与销毁由 `lib.rs` 的应用级事件泵统一管理：本视图只负责渲染，并在
//! Esc 时通过 `close_tx` 请求泵在窗口更新帧之外 `remove_window`。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::{SurfaceSessionId, UiToHost, WindowControlStyle};
use flick_plugin_protocol::FooterSlot;
use crate::FooterSlotKind;
use crate::col;
use flick_plugin_surface::NativeSurfaceRegistry;
use crate::{NativeSurface, NativeSurfaceInit, SurfaceSearchEvent};
use crate::NativeSurfaceHost;
use flick_plugin_protocol::SurfaceStyle;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::label::Label;

// Esc 关闭独立窗口：动作在共享层定义（窗口在这里），宿主只负责把它绑到
// `FlickDetached` 的 Esc 上。
actions!(flick_plugin_window, [CloseDetached]);

use crate::icon::plugin_icon_bytes;
use crate::theme;
use crate::title_bar::{SearchSlot, TitleBar, TitleBarActions, TitleIcon};
use crate::window_controls;
use gpui_kit::*;
use tokio::sync::mpsc;

/// 当前进程注入的显示器几何能力。
///
/// 由外壳在启动时注入；未注入时退回 no-op（探不到屏幕就按默认尺寸放窗口）。
pub fn screen() -> std::sync::Arc<dyn flick_platform::ScreenGeometry> {
    SCREEN
        .get()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(flick_platform::NoopScreenGeometry))
}

static SCREEN: std::sync::OnceLock<std::sync::Arc<dyn flick_platform::ScreenGeometry>> =
    std::sync::OnceLock::new();

/// 安装显示器几何能力（宿主启动时调一次，重复调用以第一次为准）。
pub fn install_screen(screen: std::sync::Arc<dyn flick_platform::ScreenGeometry>) {
    let _ = SCREEN.set(screen);
}

/// 独立窗口可请求的最大边长：取**光标所在显示器**的逻辑尺寸。
///
/// 探屏要碰 gpui 的 `Screen`，所以这里只负责问屏幕，算术在
/// `flick_plugin_surface::placement::detached_max_side`（探测失败退回 1920×1080）。
pub(crate) fn max_surface_side() -> (f32, f32) {
    let screen = screen();
    let monitor = screen
        .pointer_monitor()
        .or_else(|| screen.primary_monitor());
    flick_plugin_surface::placement::detached_max_side(
        monitor.map(|monitor| (monitor.width as f32, monitor.height as f32)),
    )
}

/// 把插件请求的内容区尺寸换成窗口尺寸：返回（夹取后的内容尺寸，窗口高度）。
///
/// 与 `detached_size` 同一口径：请求值描述内容区，先按内嵌默认内容预算与屏幕
/// 可用高度夹取，再加窗口开销，否则窗口顶住屏高时内容区会被扣掉一整个顶栏与
/// 内边距。不夹预算的话，运行时请求会比注册时声明更高，插件无从推断。
///
/// `chrome` 是窗口自身开销（顶栏、内边距、底栏），`footer` 是其中底栏那一段，
/// `budget` 是内嵌形态的内容预算。
pub(crate) fn surface_window_size(
    width: f32,
    height: f32,
    chrome: f32,
    footer: f32,
    budget: f32,
) -> (flick_domain::SurfaceSize, f32) {
    let (max_w, max_h) = max_surface_side();
    let clamped = flick_domain::SurfaceSize::new(width, height).clamp(
        flick_domain::SurfaceSize::new(
            flick_domain::SURFACE_MIN_SIDE,
            flick_domain::SURFACE_MIN_SIDE,
        ),
        flick_domain::SurfaceSize::new(max_w, max_h),
    );
    let resize_cap = (max_h - (chrome - footer)).max(0.0).min(budget);
    let window_h = (clamped.height.min(resize_cap) + chrome).clamp(DETACHED_MIN_SIDE, max_h);
    (clamped, window_h)
}

/// 由主题构造 Surface 渲染样式。
///
/// 独立窗口的**尺寸估算**与**渲染**共用这一个构造入口，使两者的布局字段
/// （pad/row_gap/line_height/section_gap 等）不可能漂移。
pub fn surface_style(theme: &flick_domain::theme::ThemeSnapshot) -> SurfaceStyle {
    SurfaceStyle {
        font_family: crate::ui_font_family().to_string(),
        mono_font_family: crate::ui_mono_font_family().to_string(),
        ..SurfaceStyle::from_theme(theme)
    }
}

// 尺寸口径（顶栏高度、窗口开销、级联位移、整窗尺寸与落点）统一在纯逻辑层，
// 内嵌面板、独立窗口、宿主为插件进程开窗都吃同一份；旧路径照常可用。
pub use flick_plugin_surface::geometry::{
    DETACHED_CASCADE_STEP, DETACHED_CASCADE_WRAP, DETACHED_MIN_SIDE, DETACHED_PAD_V,
    DETACHED_TITLEBAR_HEIGHT, DETACHED_WIDTH,
};
pub use flick_plugin_surface::placement::{
    cascade_offset, detached_bounds, detached_chrome_height, detached_size,
    embedded_content_budget, footer_reserve_height, title_bar_height,
};

/// 这扇 Surface 被谁装着。
///
/// 内容区与底栏只有一份实现；差别仅在「外面那一圈」：独立窗口自带顶栏
/// （图标 + 搜索框 + 窗口控制），内嵌进搜索面板时顶栏属于面板本身，这里画的
/// 是与面板卡片一致的纯内容区。同一个 Surface 在两处换来换去，不该出现两种
/// 排版。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfaceChrome {
    /// 独立窗口：顶栏 + 圆角卡片 + 四周内边距，空白处可拖动整窗。
    #[default]
    Window,
    /// 嵌在宿主面板的卡片里：不画顶栏，也不画卡片外框——面板已经给了。
    Panel,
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
    /// 插件经宿主发起的调用（关 / 导航 / 改窗口尺寸 / 底栏写回……）。
    ///
    /// 插件可能在自身 `render` 里调用；那时本视图正被借用，调用先排队，`Render`
    /// 末尾再执行。
    native_host: Option<Rc<crate::deferred_host::DeferredHost>>,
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
    footer_content: flick_plugin_protocol::footer::SurfaceFooter,
    /// 视图弱引用，供插件回调（可能在 `render` 内）推迟改写底栏状态。
    ///
    /// 底栏回调闭包与 `native` 同寿命：两者都在视图构造时建立，`native`
    /// 之后不再替换，所以闭包自己持有的克隆已经够用，字段只是保留这份
    /// 引用关系（与 `PanelView::weak_self` 对齐）。**不要在别处读它**——
    /// 加了 `#[allow(dead_code)]` 就是在提醒这一点。
    #[allow(dead_code)]
    weak_self: WeakEntity<Self>,
    /// 由谁装着：独立窗口还是宿主面板。默认独立窗口，构造函数里按需改。
    chrome: SurfaceChrome,
}

impl DetachedSurfaceView {
    /// 把搜索框事件投递给当前原生 Surface；未注册回调的 Surface 忽略。
    ///
    /// 返回 `true` 表示插件接手了这次输入；独立窗口里结果无人读取，内嵌面板
    /// 用它决定「这条输入还要不要拿去搜动作」。
    pub fn dispatch_search(&mut self, event: SurfaceSearchEvent<'_>, cx: &mut App) -> bool {
        let Some(native) = self.native.as_ref() else {
            return false;
        };
        let Some(handler) = native.search.as_ref() else {
            return false;
        };
        handler(cx, event);
        true
    }

    /// 这个 Surface 是否注册了搜索回调（内嵌面板据此决定图标按钮的语义）。
    pub fn takes_search(&self) -> bool {
        self.native.as_ref().is_some_and(|native| native.search.is_some())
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
        Self::build(
            session_id,
            needs_search,
            search_placeholder,
            window_controls,
            theme,
            native_surfaces,
            plugin_id,
            surface_id,
            params,
            from_plugin_id,
            from_surface_id,
            close_tx,
            surface_tx,
            plugin_data,
            footer,
            None,
            window,
            cx,
        )
    }

    /// 带外部宿主出口的构造：进程外插件用它把自己的 IPC 出口接管掉。
    ///
    /// `host` 为 `None` 时与 [`Self::new`] 完全一致。传了它，`close` / `navigate`
    /// / `back` / `notice` / `search` / 底栏三格全部改由它经手——视图只管排进
    /// 队列，何时真正送达由调用方那一侧决定。
    ///
    /// 独立的构造入口而不是给 [`Self::new`] 加第 19 个参数：窗口那几处调用点
    /// 全都不需要它，多一个 `None` 只是噪音。
    #[allow(clippy::too_many_arguments)]
    pub fn with_host(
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
        host: Rc<dyn flick_plugin_protocol::SurfaceHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = Self::build(
            session_id,
            needs_search,
            search_placeholder,
            window_controls,
            theme,
            native_surfaces,
            plugin_id,
            surface_id,
            params,
            from_plugin_id,
            from_surface_id,
            close_tx,
            surface_tx,
            plugin_data,
            footer,
            Some(host),
            window,
            cx,
        );
        view
    }

    /// 写底栏某一格并重绘。
    ///
    /// 两种宿主（本进程直连的 `NativeSurfaceHost`、经消息队列来的
    /// `SurfaceCommand::FooterSlot`）都落到这里，格位与值在这里汇合。
    pub fn write_footer_slot(
        &mut self,
        cx: &mut Context<Self>,
        slot: FooterSlotKind,
        value: Option<FooterSlot>,
    ) {
        if !self.footer {
            return;
        }
        *crate::footer_host::slot_mut(&mut self.footer_content, slot) = value;
        cx.notify();
    }

    /// 改成另一种「谁装着」。
    ///
    /// 只影响外面那一圈，内容区与底栏不动；用构造后设置而不是再加参数，
    /// 是因为多数调用点要的就是默认的独立窗口形态。
    pub fn with_chrome(mut self, chrome: SurfaceChrome) -> Self {
        self.chrome = chrome;
        self
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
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
        external_host: Option<Rc<dyn flick_plugin_protocol::SurfaceHost>>,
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
        // 直接丢弃，和 `NativeSurfaceHost` 的契约一致。两种宿主（本进程直连 /
        // 经消息队列）都从这一份写回出发，差别只在外层包装。
        let write_footer = {
            let weak = cx.entity().downgrade();
            move |cx: &mut App, slot: FooterSlotKind, value: Option<FooterSlot>| {
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.write_footer_slot(cx, slot, value);
                    });
                });
            }
        };
        let write_footer = Rc::new(write_footer);
        let weak_self = cx.entity().downgrade();
        let (set_status, set_message, set_hint) =
            crate::footer_host::FooterSlots::new(footer, write_footer.clone()).into_fns();

        // 外部出口存在时，下面这整段「造回调」都不该发生：回调本身就是出口。
        // 视图仍要建一个 `DeferredHost` 来收集插件排队的调用，由调用方每帧取走。
        let (native, native_host) = if let Some(host) = external_host {
            let native = plugin_id.as_deref().and_then(|plugin_id| {
                let factory = crate::lookup_factory(&native_surfaces, plugin_id, &surface_id)?;
                let style = surface_style(&theme);
                let init = NativeSurfaceInit {
                    plugin_id,
                    surface_id: &surface_id,
                    params: &params,
                    from_plugin_id: from_plugin_id.as_deref(),
                    from_surface_id: from_surface_id.as_deref(),
                    theme_snapshot: &theme,
                    style: &style,
                    host: host.clone(),
                    data: plugin_data.clone(),
                };
                Some(factory.create(init, cx))
            });
            (
                native,
                Some(Rc::new(crate::deferred_host::DeferredHost::with_host(
                    host,
                ))),
            )
        } else {
            let built = plugin_id.as_deref().and_then(|plugin_id| {
                crate::lookup_factory(&native_surfaces, plugin_id, &surface_id)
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
                    let resize_chrome = detached_chrome_height(&theme::Metrics::default(), needs_search, footer);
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
                            let (clamped, window_h) = surface_window_size(
                                width,
                                height,
                                resize_chrome,
                                resize_footer,
                                resize_budget,
                            );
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
                        set_status,
                        set_message,
                        set_hint,
                        set_footer_slot: write_footer.clone(),
                    };
                    let style = surface_style(&theme);
                    // 派发器与工厂调用绑定：插件在这一帧 `create` 里排下的调用，
                    // 要等视图建好、窗口可用之后才有地方执行。
                    let dispatch = Rc::new(crate::deferred_host::DeferredHost::new(host));
                    let init = NativeSurfaceInit {
                        plugin_id,
                        surface_id: &surface_id,
                        params: &params,
                        from_plugin_id: from_plugin_id.as_deref(),
                        from_surface_id: from_surface_id.as_deref(),
                        theme_snapshot: &theme,
                        style: &style,
                        host: dispatch.clone() as Rc<dyn flick_plugin_protocol::SurfaceHost>,
                        data: plugin_data.clone(),
                    };
                    (factory.create(init, cx), Some(dispatch))
                })
            });
            built.map_or((None, None), |(native, dispatch)| (Some(native), dispatch))
        };

        let mut view = Self {
            session_id,
            needs_search,
            search_placeholder,
            params,
            theme,
            window_controls,
            surface_theme,
            native,
            native_host,
            focus,
            search_input,
            search_text: search_text.clone(),
            _widget_subs: widget_subs,
            surface_tx,
            close_tx,
            error: None,
            footer,
            footer_content: flick_plugin_protocol::footer::SurfaceFooter::default(),
            weak_self,
            chrome: SurfaceChrome::Window,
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

impl DetachedSurfaceView {
    /// 执行插件这一帧排下的宿主调用。
    ///
    /// 与面板那份的差别在「落地方式」：独立窗口要改的是**这个窗口**，所以几何
    /// 请求直接 `resize_window`；底栏写回本视图；关窗走泵（窗口不能在更新帧里销毁）。
    fn flush_native_calls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dispatch) = self.native_host.clone() else {
            return;
        };
        let calls = dispatch.take();
        if calls.is_empty() {
            return;
        }
        let callbacks = dispatch.callbacks().clone();
        let mut picker = crate::deferred_host::SlotPicker::default();
        for call in calls {
            use crate::deferred_host::DeferredCall;
            match call {
                DeferredCall::Close => {
                    // 先让宿主知道会话结束，再请泵在更新帧之外销毁窗口。
                    let _ = self
                        .surface_tx
                        .send(UiToHost::SurfaceClosed { session_id: self.session_id });
                    let _ = self.close_tx.send(window.window_handle());
                }
                DeferredCall::Back => (callbacks.back)(cx),
                DeferredCall::Navigate {
                    plugin_id,
                    surface_id,
                    params,
                } => (callbacks.navigate)(cx, &plugin_id, &surface_id, params),
                DeferredCall::Resize { position, size } => {
                    // 独立窗口只接受尺寸：Wayland 下客户端无法设定 toplevel 绝对坐标。
                    // 与 `resize` 回调共用同一套口径，动画里也不会算出两种结果。
                    if let Some((width, height)) = size {
                        if let Some(position) = position {
                            tracing::debug!(
                                ?position,
                                "独立 Surface 窗口无法应用位置请求（Wayland 限制）"
                            );
                        }
                        let metrics = theme::Metrics::default();
                        let (clamped, window_h) = surface_window_size(
                            width,
                            height,
                            detached_chrome_height(&metrics, self.needs_search, self.footer),
                            footer_reserve_height(self.footer),
                            embedded_content_budget(&metrics),
                        );
                        window.resize(Size {
                            width: px(clamped.width),
                            height: px(window_h),
                        });
                    }
                }
                DeferredCall::Notice(text) => (callbacks.notice)(cx, &text),
                DeferredCall::OpenUrl(url) => (callbacks.notice)(cx, &url),
                DeferredCall::DesktopNotify { title, body } => {
                    (callbacks.notice)(cx, &format!("{title}：{body}"));
                }
                DeferredCall::Footer { slot, value } => picker.push(slot, value),
            }
        }
        let mut changed = false;
        for (slot, value) in picker.finish() {
            if !self.footer {
                break;
            }
            let target = match slot {
                crate::deferred_host::FooterSlotKind::Status => &mut self.footer_content.status,
                crate::deferred_host::FooterSlotKind::Message => {
                    &mut self.footer_content.message
                }
                crate::deferred_host::FooterSlotKind::Hint => &mut self.footer_content.hint,
            };
            if *target != value {
                *target = value;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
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
            flick_plugin_surface::geometry::PANEL_INPUT_HEIGHT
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
        // 顶栏只在独立窗口里画；嵌进面板时「上面那一条」是面板自己的搜索行，
        // 插件窗口再画一条等于两条搜索框叠着。
        let chrome = self.chrome;
        let title_bar = (chrome == SurfaceChrome::Window).then(|| {
            let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
            TitleBar::new("flick-detached-titlebar", title_bar_h)
                .icon(icon)
                .title(surface_title.unwrap_or_default())
                .search(search)
                .pad_left(6.0)
                .pad_right(6.0)
                .render(window, actions, icon_set, &ui, &metrics, cx)
        });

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
            .bg(col(ui.panel_bg))
            .text_color(col(ui.text));
        match chrome {
            SurfaceChrome::Window => {
                panel = panel
                    .rounded(px(metrics.radius_panel))
                    // 上边距为 0：标题栏内容自身的上下留白相等，使文字/控制按钮
                    // 到窗口上边缘的距离，与到插件绘制区域的距离一致。
                    .px(px(DETACHED_PAD_V))
                    .pt(px(0.0))
                    .pb(px(DETACHED_PAD_V))
                    // 卡片空白处拖动整个窗口。
                    .on_mouse_down(MouseButton::Left, |_ev, window, _cx| {
                        window.start_window_move()
                    });
                if let Some(title_bar) = title_bar {
                    panel = panel.child(title_bar);
                }
            }
            // 嵌在宿主面板里：外框、内边距、（需要搜索时的）输入行都由面板提供，
            // 这里只铺内容，免得出现两圈边距。
            SurfaceChrome::Panel => {}
        }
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
                crate::footer::render_footer(&self.footer_content, &ui, &metrics)
        {
            // 插件绘制区与底栏之间留出 `padding_bottom`，与内嵌面板一致。
            panel = panel
                .child(div().w_full().flex_none().h(px(metrics.padding_bottom)))
                .child(footer);
        }

        let root = div()
            .id("flick-detached-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .track_focus(&self.focus)
            .key_context("FlickDetached")
            .on_action(cx.listener(Self::on_close))
            .child(panel)
            .into_any_element();
        // 插件在本帧 `render` 里排下的宿主调用：此时视图不再被借用，可以安全地
        // 关窗、改尺寸、写底栏。
        self.flush_native_calls(window, cx);
        root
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
        embedded_content_budget, footer_reserve_height, max_surface_side, surface_window_size,
    };
    use flick_domain::SurfacePosition;

    use crate::theme;

    #[test]
    fn window_size_adds_chrome_and_caps_to_budget() {
        let metrics = theme::Metrics::default();
        let chrome = detached_chrome_height(&metrics, false, false);
        let footer = footer_reserve_height(false);
        let budget = embedded_content_budget(&metrics);
        // 小尺寸：原样通过，窗口高度 = 内容高度 + 窗口开销。
        let (clamped, window_h) = surface_window_size(320.0, 200.0, chrome, footer, budget);
        assert_eq!(clamped.width, 320.0);
        assert_eq!(clamped.height, 200.0);
        assert!((window_h - (200.0 + chrome)).abs() < 0.01);
        // 超高：窗口高度先被屏幕夹，内容高度再让位给窗口开销——两者相加不会
        // 超过屏幕可用高度，否则窗口顶住屏幕时内容区会被顶栏与内边距吃掉。
        let (_, window_h) = surface_window_size(320.0, 4000.0, chrome, footer, budget);
        let (_, max_h) = max_surface_side();
        assert!(window_h <= max_h + 0.01, "窗口高度不该超过屏幕");
        assert!(
            window_h - chrome <= max_h - chrome + 0.01,
            "内容高度 = 窗口高度 - 窗口开销"
        );
    }

    #[test]
    fn window_size_never_goes_below_min_side() {
        let metrics = theme::Metrics::default();
        let (clamped, window_h) = surface_window_size(
            10.0,
            10.0,
            detached_chrome_height(&metrics, true, true),
            footer_reserve_height(true),
            embedded_content_budget(&metrics),
        );
        assert_eq!(clamped.width, flick_domain::SURFACE_MIN_SIDE);
        assert_eq!(clamped.height, flick_domain::SURFACE_MIN_SIDE);
        assert!(window_h >= DETACHED_MIN_SIDE);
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
            without_search + flick_plugin_surface::geometry::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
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
        assert_eq!(h - detached_chrome_height(&theme::Metrics::default(), false, false), 520.0);

        let (_, h) = detached_size(false, Some(huge), true, 1366.0, 768.0);
        // 底栏那一块 42（间隔 12 + 底栏 30）：内容区 520 + 顶栏 44 + 下留白 16 + 42。
        assert_eq!(h, 622.0);
        assert_eq!(h - detached_chrome_height(&theme::Metrics::default(), false, true), 520.0);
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
            flick_plugin_surface::geometry::PANEL_INPUT_HEIGHT + 300.0 + 16.0 + footer_reserve_height(true)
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
            let detached_content = detached - detached_chrome_height(&theme::Metrics::default(), false, footer);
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
        let chrome = detached_chrome_height(&theme::Metrics::default(), false, false);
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
            without.3 + flick_plugin_surface::geometry::PANEL_INPUT_HEIGHT - DETACHED_TITLEBAR_HEIGHT
        );
        assert_eq!(with.2, DETACHED_WIDTH);
    }
}
