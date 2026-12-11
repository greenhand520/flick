//! `flick-shell-gpui` — 基于 gpui-kit 的 Flick 搜索面板外壳。

pub mod detached {
    //! 兼容路径：`DetachedSurfaceView` 已移至 `view::detached`。
    pub use crate::view::detached::*;
}
pub mod home;
pub mod panel;
pub mod platform;
pub mod theme;
pub mod view;
pub(crate) mod window_controls;

pub use flick_application::presenter::{PanelAction, PanelEvent, PanelState, SelectionState};
pub use panel::PanelView;
pub use panel::{AppState, Effect, UiEvent, desired_size};
pub use theme::{Metrics, ThemeMode, UiTheme};
pub use view::detached::DetachedSurfaceView;

use crate::panel::{DetachPayload, clipboard_watch};
use flick_domain::{
    HomeTab, HostToUi, InvocationId, SurfaceSessionId, UiToHost, WindowControlStyle,
};
use gpui_kit::layer_shell::{
    Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
};
use gpui_kit::*;
use std::time::Duration;
use tokio::sync::mpsc;

/// daemon 注入的插件私有数据存储；由 `run_with_config` 在启动时设置一次。
static PLUGIN_DATA: std::sync::OnceLock<
    Option<std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
> = std::sync::OnceLock::new();

/// 读取当前进程注入的插件数据存储（独立 demo 为 `None`）。
pub(crate) fn plugin_data() -> Option<std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>>
{
    PLUGIN_DATA.get().cloned().flatten()
}

/// daemon 注入的显示器几何能力；独立 demo 使用 no-op 实现。
static SCREEN: std::sync::OnceLock<std::sync::Arc<dyn flick_platform::ScreenGeometry>> =
    std::sync::OnceLock::new();

/// 读取当前进程注入的显示器几何能力。
pub(crate) fn screen() -> std::sync::Arc<dyn flick_platform::ScreenGeometry> {
    SCREEN
        .get()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(platform::NoopScreenGeometry))
}

/// 诊断：设置 `FLICK_MEM_TRACE=1` 时打印进程当前 RSS（单位 MB），
/// 便于定位内存增长发生在窗口创建、Surface 渲染还是窗口销毁等哪个阶段。
pub(crate) fn mem_trace(label: &str) {
    if std::env::var_os("FLICK_MEM_TRACE").is_none() {
        return;
    }
    let Ok(statm) = std::fs::read_to_string("/proc/self/statm") else {
        return;
    };
    let pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    eprintln!("[MEM] {label} rss={}MB", pages * 4096 / (1024 * 1024));
}

/// 在应用线程上销毁窗口（忽略句柄已失效的情况）。
fn close_window(cx: &mut AsyncApp, handle: AnyWindowHandle) {
    mem_trace("window_close_begin");
    let _ = cx.update(|app| {
        let _ = handle.update(app, |_, window, _| window.remove_window());
    });
    mem_trace("window_close_end");
}

/// 是否已就「当前合成器不支持 wlr-layer-shell」打印过警告。
///
/// 每次打开面板都会尝试 layer-shell 并回退，若每次都 `warn!` 会刷屏；
/// 用原子标志保证每个进程只打印一次。
static LAYER_SHELL_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 向面板视图投递一条宿主事件（面板已关闭或视图类型不符时静默忽略）。
fn dispatch_panel_event(cx: &mut AsyncApp, handle: AnyWindowHandle, ev: HostToUi) {
    let _ = cx.update(|app| {
        let _ = handle.update(app, |anyview, window, app2| {
            if let Ok(view) = anyview.downcast::<PanelView>() {
                view.update(app2, |v, cx2| v.on_host(ev, window, cx2));
            }
        });
    });
}
/// 把一条主页事件投递到主页窗口（窗口已关闭或视图类型不符时忽略）。
pub(crate) fn dispatch_home_event(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    event: home::HomeEvent,
) {
    let _ = cx.update(|app| {
        let _ = handle.update(app, |anyview, window, app2| {
            if let Ok(view) = anyview.downcast::<home::HomeWindowView>() {
                view.update(app2, |v, cx2| v.dispatch_home(event, window, cx2));
            }
        });
    });
}

/// 打开主页窗口的请求（页签 + 当前主题在泵里取）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HomeOpenRequest {
    /// 目标页签（托盘「主页」「设置」与搜索框左图标共用）。
    pub(crate) tab: HomeTab,
}

/// 主页窗口的窗口选项：普通系统标题栏窗口（设计 D1），900×640 起步。
///
/// 与面板/独立 Surface 不同，主页是用户可移动、可调整大小的常规窗口，
/// 背景不透明、自绘标题栏（与独立 Surface 窗一致，走 `window_controls` 按钮）。
pub(crate) fn home_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        // 自绘标题栏：窗口控制按钮由主页视图绘制，不交给合成器。
        titlebar: None,
        is_resizable: true,
        is_movable: true,
        kind: WindowKind::Normal,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_decorations: Some(WindowDecorations::Client),
        // 主页是常规不透明窗口，不需要透明混合。
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        app_id: Some(flick_domain::APP_ID.into()),
        window_min_size: Some(size(
            px(home::HOME_WINDOW_MIN_WIDTH),
            px(home::HOME_WINDOW_MIN_HEIGHT),
        )),
        ..Default::default()
    }
}

/// 仅当事件属于「当前主页发起的动作」时返回 true。
///
/// 泵用它决定 `InvocationCompleted` / 自发的 `SurfaceOpened` 应路由到
/// 主页窗口还是搜索面板；`home_active` 为 `None` 时永远不命中。
pub(crate) fn home_active_result_target(
    home_active: Option<InvocationId>,
    invocation_id: InvocationId,
) -> bool {
    home_active == Some(invocation_id)
}

/// 把主页动作返回的 `SurfaceOpen` 转成独立 Surface 窗口负载。
///
/// 主页首开 Surface 没有「来自面板哪个 Surface」的会话栈，
/// `from_plugin_id` / `from_surface_id` 原样透传给目标插件；
/// `session_id` 直接挂载，原生实现才能复用同一会话。
pub(crate) fn detach_payload_from_surface(open: flick_domain::SurfaceOpen) -> DetachPayload {
    DetachPayload {
        session_id: Some(open.session_id),
        needs_search: open.needs_search,
        search_placeholder: open.search_placeholder,
        plugin_id: open.plugin_id,
        surface_id: open.surface_id,
        params: open.params,
        from_plugin_id: open.from_plugin_id,
        from_surface_id: open.from_surface_id,
        geometry: open.geometry,
        footer: open.footer,
    }
}

/// 打开（或激活并切页）单实例主页窗口。
///
/// 已存在：仅激活 + 页签不同才发 `HomeEvent::Open`。不存在：按显示器
/// 边界计算 900×640 的窗口并创建 [`HomeWindowView`]。打开主页会隐藏
/// 搜索面板（不销毁独立 Surface 窗口）；关闭主页**不会**自动恢复面板。
pub(crate) fn ensure_home_window(
    app: &mut App,
    home: &mut Option<AnyWindowHandle>,
    tab: HomeTab,
    host_tx: mpsc::UnboundedSender<UiToHost>,
    home_active_tx: mpsc::UnboundedSender<InvocationId>,
    home_close_tx: mpsc::UnboundedSender<()>,
    window_controls: WindowControlStyle,
    theme: flick_domain::theme::ThemeSnapshot,
) {
    if let Some(h) = *home {
        let alive = h
            .update(app, |_, window, _| {
                window.activate_window();
            })
            .is_ok();
        if !alive {
            *home = None;
        } else {
            let _ = h.update(app, |anyview, _window, _app2| {
                if let Ok(view) = anyview.downcast::<home::HomeWindowView>() {
                    view.update(_app2, |_v, cx| {
                        // 页签相同：HomeWindowState::update 对 Open 同页是 no-op。
                        let _ = cx;
                        _v.dispatch_home(home::HomeEvent::Open(tab), _window, cx);
                    });
                }
            });
            return;
        }
    }
    // 优先落在鼠标所在屏（与搜索面板一致）；Wayland 下 `primary_display()` 恒为
    // None，直接取 `displays().next()` 在多显示器时可能落到非当前屏。
    let bounds = match crate::screen().pointer_monitor() {
        Some(monitor) => Bounds::new(
            point(px(monitor.x as f32), px(monitor.y as f32)),
            size(px(monitor.width as f32), px(monitor.height as f32)),
        ),
        None => app
            .displays()
            .into_iter()
            .next()
            .map(|display| display.bounds())
            .unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(800.0)))),
    };
    let (x, y, w, hgt) = home::home_window_bounds((
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    ));
    let window_bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(hgt)));
    let options = home_window_options(window_bounds);
    tracing::debug!(
        x,
        y,
        width = w,
        height = hgt,
        tab = ?tab,
        "打开主页窗口"
    );
    let host_tx1 = host_tx.clone();
    let theme1 = theme;
    let home_active_tx1 = home_active_tx.clone();
    let result = app.open_window(options, move |window, cx| {
        window.set_window_title("主页");
        cx.new(|cx| {
            home::HomeWindowView::new(
                host_tx1,
                home_active_tx1,
                home_close_tx,
                tab,
                theme1,
                window_controls,
                window,
                cx,
            )
        })
    });
    match result {
        Ok(h) => {
            *home = Some(h.into());
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to open home window");
        }
    }
}

/// 打开主页窗口时隐藏搜索面板（不销毁独立 Surface 窗口）。
pub(crate) fn hide_panel_if_open(cx: &mut AsyncApp, handle: &mut Option<AnyWindowHandle>) {
    if let Some(h) = handle.take() {
        close_window(cx, h);
    }
}

/// 空态（仅搜索行）高度，与 `theme::Metrics.input_height` 一致。
pub(crate) const PANEL_INPUT_HEIGHT: f32 = 64.0;
/// 面板卡片顶部距屏幕顶部的基准偏移（逻辑像素）。
/// 增大此值 = 搜索框整体下移；它不影响搜索行高度 `theme::Metrics::input_height`。
pub(crate) const PANEL_TOP_MARGIN: f32 = 300.0;

/// 解析一个 fontconfig 族的首选名称（`fc-match` 输出的第一个族名）。
fn fc_family(query: &str) -> Option<String> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{family}", query])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.split(',')
        .next()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// 该族是否**精确安装**（`fc-match` 未回退到别的族名）。
fn font_installed(family: &str) -> bool {
    fc_family(family)
        .map(|resolved| resolved.eq_ignore_ascii_case(family))
        .unwrap_or(false)
}

fn resolve_font(candidates: &[&str], generic: &str) -> String {
    candidates
        .iter()
        .find(|family| font_installed(family))
        .map(|family| (*family).to_string())
        .or_else(|| fc_family(generic))
        .unwrap_or_else(|| generic.to_string())
}

/// UI 无衬线字体族。gpui-kit 默认的 `.SystemUIFont` 是 macOS 别名，Linux 上不存在，
/// 会触发 `gpui::text_system: failed to load font ...: no font found` 告警；这里探测
/// 一个真实安装的族（优先含 CJK 的 Noto Sans CJK，避免中文缺字）。
pub fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        resolve_font(
            &[
                "Noto Sans CJK SC",
                "Noto Sans",
                "Adwaita Sans",
                "DejaVu Sans",
                "Liberation Sans",
            ],
            "sans-serif",
        )
    })
}

/// UI 等宽字体族（同样避免 `.SystemUIFont` 之类不存在的别名）。
pub fn ui_mono_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        resolve_font(
            &[
                "Noto Sans Mono CJK SC",
                "Noto Sans Mono",
                "Adwaita Mono",
                "DejaVu Sans Mono",
                "Liberation Mono",
            ],
            "monospace",
        )
    })
}
/// 探测初始主题：env 覆盖 > 系统颜色方案（gsettings）> 暗色回退。
///
/// 主题的权威来源是设置数据库（`core.theme.mode`，由守护进程经
/// [`ShellConfig`] 注入）；本函数只在该来源不可用时兜底。
///
/// 不使用 ashpd 的 portal —— 其 `tokio` feature 与 gpui 的 `async-io` feature 冲突，
/// 会触发 compile_error。这里用 `gsettings` 做尽力而为的探测。
pub fn detect_initial_theme() -> ThemeMode {
    // 1) 显式环境变量覆盖。
    if let Ok(v) = std::env::var("FLICK_SHELL_THEME") {
        match v.trim().to_ascii_lowercase().as_str() {
            "light" => return ThemeMode::Light,
            "dark" => return ThemeMode::Dark,
            _ => {}
        }
    }

    // 3) 系统颜色方案。
    if let Ok(output) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.contains("prefer-light") {
                return ThemeMode::Light;
            }
            if stdout.contains("prefer-dark") {
                return ThemeMode::Dark;
            }
        }
    }

    // 4) 暗色回退。
    ThemeMode::Dark
}

/// 用默认探测的主题运行。
pub fn run(host_tx: mpsc::UnboundedSender<UiToHost>, host_rx: mpsc::UnboundedReceiver<HostToUi>) {
    run_with_theme(
        host_tx,
        host_rx,
        detect_initial_theme(),
        std::sync::Arc::new(platform::NoopScreenGeometry),
    );
}

/// 显示搜索面板：无窗口则创建，然后激活、投递 `ShowSearchPanel` 并聚焦输入框。
///
/// 供宿主事件（`HostToUi::ShowSearchPanel`）与主页标题栏搜索框共用。
#[allow(clippy::too_many_arguments)]
fn show_search_panel(
    cx: &mut AsyncApp,
    handle: &mut Option<AnyWindowHandle>,
    activation_token: Option<String>,
    host_tx_open: &mpsc::UnboundedSender<UiToHost>,
    hide_tx_open: &mpsc::UnboundedSender<()>,
    detach_tx_open: &mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
    theme_tx_open: &mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
    home_tx_open: &mpsc::UnboundedSender<HomeOpenRequest>,
    clipboard_watch: &clipboard_watch::ClipboardWatch,
    current_config: &ShellConfig,
    native_surfaces: &std::sync::Arc<flick_plugin_surface::NativeSurfaceRegistry>,
) {
    let alive = cx.update(|app| handle.map_or(false, |h| h.update(app, |_, _, _| {}).is_ok()));
    if !alive {
        match cx.update(|app| {
            open_panel_window(
                app,
                host_tx_open.clone(),
                hide_tx_open.clone(),
                detach_tx_open.clone(),
                theme_tx_open.clone(),
                home_tx_open.clone(),
                clipboard_watch.clone(),
                current_config.clone(),
                native_surfaces.clone(),
            )
        }) {
            Ok(h) => *handle = Some(h),
            Err(err) => {
                eprintln!("flick: failed to open GPUI panel window: {err}");
                return;
            }
        }
    }
    if let Some(h) = *handle {
        let _ = cx.update(|app| {
            let _ = h.update(app, |anyview, window, app2| {
                // 新窗口映射后请求激活并聚焦输入框。
                window.activate_window();
                if let Ok(view) = anyview.downcast::<PanelView>() {
                    view.update(app2, |v, cx2| {
                        v.on_host(
                            HostToUi::ShowSearchPanel {
                                activation_token: activation_token.clone(),
                            },
                            window,
                            cx2,
                        );
                        v.focus_input(window, cx2);
                    });
                }
            });
        });
    }
}

/// 打开面板窗口：**固定全屏透明 overlay**，内部只绘制顶部面板卡片。
///
/// 参考 `awari` 的做法：窗口尺寸固定为显示器大小，结果增减只改变内部卡片高度，
/// 从不 `window.resize`（Wayland 下 resize 会引发输入法/键盘焦点抖动，表现为
/// Delete/Backspace 误隐藏）。Wayland 优先用 layer-shell overlay；不支持时回退
/// 普通全屏透明窗口（纯 Wayland 实现，不做特殊平台补丁）。
fn open_panel_window(
    app: &mut App,
    host_tx: mpsc::UnboundedSender<UiToHost>,
    hide_tx: mpsc::UnboundedSender<()>,
    detach_tx: mpsc::UnboundedSender<(DetachPayload, flick_domain::theme::ThemeSnapshot)>,
    theme_tx: mpsc::UnboundedSender<flick_domain::theme::ThemeSnapshot>,
    home_tx: mpsc::UnboundedSender<HomeOpenRequest>,
    clipboard_watch: clipboard_watch::ClipboardWatch,
    config: ShellConfig,
    native_surfaces: std::sync::Arc<flick_plugin_surface::NativeSurfaceRegistry>,
) -> Result<AnyWindowHandle, String> {
    // `primary_display()` 在 Wayland 后端恒为 `None`，只能取 `displays()` 的第一块
    // 显示器，否则窗口会退化成 1280×800，四周露出一大片透明区域（用户看到的
    // “大的透明背景/边框”）。真正建窗时若 layer-shell 不可用，回退路径会改用鼠标
    // 所在屏的精确矩形（见 `fallback_panel_window_bounds`）。
    let bounds = match app.displays().into_iter().next() {
        Some(display) => display.bounds(),
        None => Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(800.0))),
    };
    tracing::debug!(
        x = f32::from(bounds.origin.x),
        y = f32::from(bounds.origin.y),
        width = f32::from(bounds.size.width),
        height = f32::from(bounds.size.height),
        displays = app.displays().len(),
        "打开搜索面板窗口"
    );

    let layer_options = LayerShellOptions {
        namespace: "flick:launcher".into(),
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        exclusive_zone: Some(px(0.0)),
        exclusive_edge: None,
        margin: None,
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
    };
    let options = WindowOptions {
        titlebar: None,
        is_resizable: false,
        is_movable: false,
        kind: WindowKind::LayerShell(layer_options),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // 整窗透明：只有面板卡片绘制底色；无窗口装饰/边框/阴影。
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        app_id: Some(flick_domain::APP_ID.into()),
        ..Default::default()
    };

    let host_tx1 = host_tx.clone();
    let hide_tx1 = hide_tx.clone();
    let detach_tx1 = detach_tx.clone();
    let theme_tx1 = theme_tx.clone();
    let home_tx1 = home_tx.clone();
    let clipboard_watch1 = clipboard_watch.clone();
    let native_surfaces1 = native_surfaces.clone();
    let native_surfaces2 = native_surfaces.clone();
    let config1 = config.clone();
    let result = app.open_window(options, move |window, cx| {
        cx.new(|cx| {
            PanelView::new(
                host_tx1,
                hide_tx1,
                detach_tx1,
                theme_tx1,
                home_tx1,
                clipboard_watch1,
                config1,
                native_surfaces1,
                crate::plugin_data(),
                window,
                cx,
            )
        })
    });

    // GNOME/Mutter 等无 `wlr-layer-shell` 的合成器：回退到普通全屏透明窗口。
    let result = match result {
        Ok(handle) => return Ok(handle.into()),
        Err(err) if err.downcast_ref::<LayerShellNotSupportedError>().is_some() => {
            // 只在首次回退时 warn，后续静默（否则每次开窗都会重复打印）。
            if !LAYER_SHELL_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(
                    error = %err,
                    "wlr-layer-shell is not supported by the compositor; falling back to a normal maximized transparent window"
                );
            }
            let fallback = WindowOptions {
                titlebar: None,
                is_resizable: false,
                is_movable: false,
                kind: WindowKind::Normal,
                // 直接以「最大化」状态建窗：
                // - `Display::bounds()` 在分数缩放下会算小（2880×1800@1.6667 得到
                //   1440×900），只有合成器下发的 configure 尺寸才准确，最大化/全屏
                //   才会触发这种 configure。
                // - 不能请求全屏：Mutter 会把全屏 toplevel 直接扫描输出、跳过 alpha
                //   混合，透明区域变黑并盖住壁纸。
                // - 最大化窗口仍由合成器混合 alpha，且最大化/平铺窗口不绘制窗口
                //   阴影，正好避免「阴影边框」。
                window_bounds: Some(fallback_panel_window_bounds(bounds)),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                focus: true,
                app_id: Some(flick_domain::APP_ID.into()),
                ..Default::default()
            };
            app.open_window(fallback, move |window, cx| {
                cx.new(|cx| {
                    PanelView::new(
                        host_tx,
                        hide_tx,
                        detach_tx,
                        theme_tx,
                        home_tx,
                        clipboard_watch,
                        config,
                        native_surfaces2,
                        crate::plugin_data(),
                        window,
                        cx,
                    )
                })
            })
        }
        Err(err) => Err(err),
    };
    match result {
        Ok(handle) => Ok(handle.into()),
        Err(err) => Err(err.to_string()),
    }
}

/// 无 layer-shell 回退窗口的尺寸：优先「鼠标所在屏」的精确逻辑矩形，
/// 探测失败时退化为最大化（落在工作区）。探测要读 Mutter `DisplayConfig`
/// 与合成器侧光标位置，失败一律回退，不影响开窗。
fn fallback_panel_window_bounds(bounds: Bounds<Pixels>) -> WindowBounds {
    match crate::screen().pointer_monitor() {
        Some(monitor) => {
            tracing::debug!(
                name = %monitor.name,
                x = monitor.x,
                y = monitor.y,
                width = monitor.width,
                height = monitor.height,
                "面板窗口按鼠标所在屏建窗"
            );
            WindowBounds::Windowed(Bounds::new(
                point(px(monitor.x as f32), px(monitor.y as f32)),
                size(px(monitor.width as f32), px(monitor.height as f32)),
            ))
        }
        None => {
            tracing::debug!("display probe unavailable; falling back to maximized window");
            WindowBounds::Maximized(bounds)
        }
    }
}

/// 独立 Surface 窗口的尺寸上限与屏内定位参考。
///
/// Wayland 的 `xdg_toplevel` 没有「窗口属于哪块输出」的协议：`WindowOptions::display_id`
/// 在 gpui 的 Wayland 后端只传给 layer-shell 分支（`WaylandSurfaceState::new`），普通
/// 窗口分支完全忽略它，落点由合成器决定（GNOME/Mutter 按指针所在屏放置）。
/// 因此这里解析出的显示器只用于两件事：**尺寸上限**与**屏内居中/贴光标的换算**。
struct SurfaceDisplay {
    bounds: Option<(f32, f32, f32, f32)>,
    cursor: Option<(f32, f32)>,
}

/// 解析独立 Surface 窗口的参考显示器与光标位置。
///
/// 参考屏就是**窗口实际会落在的那块屏**：Wayland 的 `xdg_toplevel` 没有「窗口属于
/// 哪块输出」的协议，`WindowOptions::display_id` 只对 layer-shell 生效，GNOME/Mutter
/// 把新窗口居中到指针所在屏。因此这里以光标所在屏为准；插件声明的显示器原点只在
/// 探测不到光标时作为回退，再回退主屏。声明值决定的是**尺寸上限与屏内偏移的参考
/// 系**，不决定落点（见 [`flick_domain::SurfacePosition`] 的 Wayland 限制说明）。
///
/// 显示器矩形取 `screen` 模块的**逻辑像素**探测结果：gpui 的 Wayland 后端按整数
/// 缩放换算 `Display::bounds()`，分数缩放下会算小，而 `screen` 直接读 Mutter
/// `DisplayConfig`。探测不到时退回 gpui 枚举出的第一块屏（`primary_display()`
/// 在 Wayland 后端恒为 `None`，不能作为主屏来源）。
fn resolve_surface_display(
    app: &mut App,
    geometry: Option<flick_domain::SurfacePosition>,
) -> SurfaceDisplay {
    let screen = crate::screen();
    use flick_domain::SurfacePosition;

    let cursor = screen.cursor_position().map(|(x, y)| (x as f32, y as f32));
    let declared = geometry.and_then(SurfacePosition::monitor_origin);
    let monitor = screen
        .pointer_monitor()
        .or_else(|| {
            declared.and_then(|(x, y)| screen.monitor_with_origin(f64::from(x), f64::from(y)))
        })
        .or_else(|| screen.primary_monitor());
    if let Some(monitor) = monitor {
        tracing::debug!(
            name = %monitor.name,
            x = monitor.x,
            y = monitor.y,
            width = monitor.width,
            height = monitor.height,
            cursor = ?cursor,
            "独立 Surface 窗口按参考显示器计算尺寸"
        );
        return SurfaceDisplay {
            bounds: Some((
                monitor.x as f32,
                monitor.y as f32,
                monitor.width as f32,
                monitor.height as f32,
            )),
            cursor,
        };
    }
    match app.displays().into_iter().next() {
        Some(display) => {
            let bounds = display.bounds();
            SurfaceDisplay {
                bounds: Some((
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                )),
                cursor,
            }
        }
        None => SurfaceDisplay {
            bounds: None,
            cursor,
        },
    }
}

/// 打开一个独立 Surface 窗口（快照渲染 + 会话交互）。
fn open_detached_window(
    app: &mut App,
    payload: DetachPayload,
    theme: flick_domain::theme::ThemeSnapshot,
    window_controls: WindowControlStyle,
    close_tx: mpsc::UnboundedSender<AnyWindowHandle>,
    host_tx: mpsc::UnboundedSender<UiToHost>,
    index: usize,
    native_surfaces: std::sync::Arc<flick_plugin_surface::NativeSurfaceRegistry>,
) -> Result<AnyWindowHandle, String> {
    let DetachPayload {
        session_id,
        needs_search,
        plugin_id,
        surface_id,
        params,
        from_plugin_id,
        from_surface_id,
        search_placeholder,
        geometry,
        footer,
    } = payload;
    let Some(session_id) = session_id else {
        return Err("detached surface requires a session".to_string());
    };
    // 位置与尺寸统一由纯函数 `detached_bounds` 计算：先按插件声明的
    // `SurfacePosition` 选显示器，再在屏内定位（`Cursor` 贴光标、其余居中 + 级联），
    // 最后逐轴夹进显示器，保证窗口完整可见。
    //
    // 坐标由合成器决定：`display_id` 在 Wayland 后端对普通窗口无效，bounds 原点
    // 只用于屏内居中/贴光标的换算，合成器可能拒不采纳。
    let target = resolve_surface_display(app, geometry);
    let (x, y, w, h) = match target.bounds {
        Some(display) => {
            detached::detached_bounds(
                display,
                target.cursor,
                index,
                needs_search,
                geometry,
                footer,
            )
        }
        None => {
            // 无显示器信息：退化为默认位置 + 默认尺寸（按常见分辨率夹取）。
            let (w, h) = detached::detached_size(needs_search, geometry, footer, 1920.0, 1080.0);
            (0.0, PANEL_TOP_MARGIN + PANEL_INPUT_HEIGHT + 24.0, w, h)
        }
    };
    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let options = WindowOptions {
        titlebar: None,
        is_resizable: true,
        is_movable: true,
        kind: WindowKind::Normal,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        app_id: Some(flick_domain::APP_ID.into()),
        ..Default::default()
    };
    let title = "Flick".to_string();
    let handle = app
        .open_window(options, move |window, cx| {
            window.set_window_title(&title);
            cx.new(|cx| {
                DetachedSurfaceView::new(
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
                    host_tx,
                    crate::plugin_data(),
                    footer,
                    window,
                    cx,
                )
            })
        })
        .map_err(|err| err.to_string())?;
    mem_trace("detached_window_opened");
    Ok(handle.into())
}

/// 用指定主题运行 GPUI 面板（阻塞直到应用退出）。
///
/// 应用级事件泵负责窗口生命周期：收到 `ShowSearchPanel` 就创建（或复用）窗口，收到
/// `HideSearchPanel` 就销毁窗口。采用「隐藏即销毁、唤起即新建」模型，使隐藏态不在任务栏
/// 留图标，且新映射的窗口更容易被合成器带到前台（规避后台应用抢焦点问题）。
pub fn run_with_theme(
    host_tx: mpsc::UnboundedSender<UiToHost>,
    host_rx: mpsc::UnboundedReceiver<HostToUi>,
    initial: ThemeMode,
    screen: std::sync::Arc<dyn flick_platform::ScreenGeometry>,
) {
    run_with_config(
        host_tx,
        host_rx,
        ShellConfig {
            theme: flick_domain::theme::ThemeSnapshot::builtin(initial.into()),
            ..ShellConfig::default()
        },
        std::sync::Arc::new(flick_plugin_surface::NativeSurfaceRegistry::new()),
        None,
        screen,
    );
}

/// 外壳启动配置（由守护进程从设置系统读出后传入）。
///
/// 主题快照不是 `Copy`，事件泵里通过 `clone` 维护「当前生效值」。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellConfig {
    /// 当前完整主题快照。
    pub theme: flick_domain::theme::ThemeSnapshot,
    /// 结果区一次展示的最大条数（`core.search.result_limit`）。
    pub result_limit: usize,
    /// 是否在搜索框下方显示最近使用一行（`core.search.show_recent`）。
    pub show_recent: bool,
    /// 自动粘贴窗口（`core.search.autopaste_secs`）；`ZERO` 表示关闭。
    pub autopaste: Duration,
    /// 自动清空窗口（`core.search.autoclear_minutes`）；`ZERO` 表示永不自动清空。
    pub autoclear: Duration,
    /// 窗口控制按钮风格（`core.theme.window_controls`）。
    pub window_controls: WindowControlStyle,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            theme: flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark),
            result_limit: flick_application::presenter::DEFAULT_RESULT_LIMIT,
            show_recent: true,
            autopaste: Duration::from_secs(6),
            autoclear: Duration::from_secs(60),
            window_controls: WindowControlStyle::Auto,
        }
    }
}

/// 用完整配置运行 GPUI 面板（阻塞直到应用退出）。
pub fn run_with_config(
    host_tx: mpsc::UnboundedSender<UiToHost>,
    host_rx: mpsc::UnboundedReceiver<HostToUi>,
    config: ShellConfig,
    native_surfaces: std::sync::Arc<flick_plugin_surface::NativeSurfaceRegistry>,
    plugin_data: Option<std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    screen: std::sync::Arc<dyn flick_platform::ScreenGeometry>,
) {
    // daemon 只注入一次；重复调用时保留首次注入的存储。
    let _ = PLUGIN_DATA.set(plugin_data);
    let _ = SCREEN.set(screen);
    // 当前生效配置：窗口重建时用最新值。
    let mut current_config = config;
    application()
        // 主页导航用到 `puzzle`/`keyboard`/`list-checks`，它们不在默认的 106 图标组件包里，
        // 因此注册全量 Lucide 图标包（1830 个），避免 debug 下刷 `warn_missing_icon`。
        .with_assets(assets::AllAssets)
        // 隐藏时会销毁唯一的窗口；用 Explicit 防止「最后一个窗口关闭 -> 进程退出」。
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            init(cx);
            // 应用级启动剪贴板轮询；窗口销毁/重建时通过克隆句柄继续复用同一观察状态。
            let clipboard_watch = clipboard_watch::ClipboardWatch::start(cx);
            // 让 gpui-kit 组件（Input/Label 等）与面板共用同一套主题快照。
            theme::apply_component_theme(&current_config.theme, None, cx);
            cx.bind_keys([
                KeyBinding::new("escape", view::HidePanel, Some("FlickPanel")),
                KeyBinding::new("up", view::SelectPrev, Some("FlickPanel")),
                KeyBinding::new("down", view::SelectNext, Some("FlickPanel")),
                KeyBinding::new("ctrl-shift-l", view::ToggleThemeAction, Some("FlickPanel")),
                KeyBinding::new("ctrl-d", view::DetachSurface, Some("FlickPanel")),
                KeyBinding::new("escape", view::CloseDetached, Some("FlickDetached")),
                KeyBinding::new("escape", view::CloseHomeWindow, Some("FlickHomeWindow")),
            ]);

            let host_tx_open = host_tx.clone();
            // 视图失焦自发隐藏时，通过该通道请求应用级泵销毁窗口（在窗口更新帧之外执行）。
            let (hide_tx, mut hide_rx) = mpsc::unbounded_channel::<()>();
            let hide_tx_open = hide_tx.clone();
            let (detach_tx, mut detach_rx) =
                mpsc::unbounded_channel::<(DetachPayload, flick_domain::theme::ThemeSnapshot)>();
            let (close_tx, mut close_rx) = mpsc::unbounded_channel::<AnyWindowHandle>();
            let detach_tx_open = detach_tx.clone();
            let close_tx_open = close_tx.clone();
            let (theme_tx, mut theme_rx) =
                mpsc::unbounded_channel::<flick_domain::theme::ThemeSnapshot>();
            let theme_tx_open = theme_tx.clone();
            let (window_controls_tx, mut window_controls_rx) =
                mpsc::unbounded_channel::<WindowControlStyle>();
            let window_controls_tx_open = window_controls_tx.clone();
            // 主页窗口：面板视图经 home_tx 请求开窗；home_rx 由泵消费。
            let (home_tx, home_rx) = mpsc::unbounded_channel::<HomeOpenRequest>();
            let (home_active_tx, home_active_rx) = mpsc::unbounded_channel::<InvocationId>();
            let (home_close_tx, home_close_rx) = mpsc::unbounded_channel::<()>();
            let home_tx_open = home_tx.clone();
            let home_close_tx_open = home_close_tx.clone();

            // 诊断采样线程：`FLICK_MEM_TRACE=1` 时每 2 秒打印一次 RSS，便于与操作时间线对齐。
            if std::env::var_os("FLICK_MEM_TRACE").is_some() {
                std::thread::spawn(|| loop {
                    std::thread::sleep(Duration::from_secs(2));
                    mem_trace("tick");
                });
            }

            // 应用级宿主事件泵（与窗口解耦）：窗口销毁后它仍存活，可再创建新窗口。
            cx.spawn(async move |cx: &mut AsyncApp| {
                let mut rx = host_rx;
                // 当前面板窗口句柄（窗口被销毁后会失效，用前需校验）。
                let mut handle: Option<AnyWindowHandle> = None;

                let mut detached: Vec<(SurfaceSessionId, AnyWindowHandle)> = Vec::new();
                let mut detach_seq: usize = 0;
                // 保持发送端存活，避免通道关闭后 select 分支忙循环。
                let _detach_tx_guard = detach_tx_open.clone();
                let _close_tx_guard = close_tx_open.clone();
                let _theme_tx_guard = theme_tx_open.clone();
                let _window_controls_tx_guard = window_controls_tx_open.clone();
                // 主页窗口句柄（单实例）与请求通道。
                let mut home: Option<AnyWindowHandle> = None;
                let mut home_rx = home_rx;
                let mut home_close_rx = home_close_rx;
                let _home_tx_guard = home_tx.clone();
                let _home_close_tx_guard = home_close_tx.clone();
                let mut home_active_rx = home_active_rx;
                let mut home_active: Option<InvocationId> = None;

                loop {
                    tokio::select! {
                        maybe = rx.recv() => {
                            let Some(event) = maybe else { break; };
                            match event {
                                HostToUi::Shutdown => {
                                    for (_, h) in detached.drain(..) {
                                        close_window(cx, h);
                                    }
                                    cx.update(|app| app.quit());
                                    break;
                                }
                                HostToUi::ShowSearchPanel { activation_token } => {
                                    show_search_panel(
                                        cx,
                                        &mut handle,
                                        activation_token,
                                        &host_tx_open,
                                        &hide_tx_open,
                                        &detach_tx_open,
                                        &theme_tx_open,
                                        &home_tx_open,
                                        &clipboard_watch,
                                        &current_config,
                                        &native_surfaces,
                                    );
                                    mem_trace("panel_opened");
                                }
                                HostToUi::ShowHome { tab } => {
                                    // 主页独立窗口：先建/激活，再隐藏搜索面板。
                                    // 关闭主页不会自动恢复面板（设计 D5）。
                                    cx.update(|app| {
                                        ensure_home_window(
                                            app,
                                            &mut home,
                                            tab,
                                            host_tx_open.clone(),
                                            home_active_tx.clone(),
                                            home_close_tx_open.clone(),
                                            current_config.window_controls,
                                            current_config.theme.clone(),
                                        );
                                    });
                                    mem_trace("home_opened");
                                    hide_panel_if_open(cx, &mut handle);
                                }

                                HostToUi::HideSearchPanel => {
                                    if let Some(h) = handle.take() {
                                        close_window(cx, h);
                                    }
                                    mem_trace("panel_hidden");
                                }
                                // 设置热更新：主题走既有的 theme 通道（同步 gpui-kit 主题、
                                // 面板与所有独立窗口）；结果上限直接应用到面板视图。
                                HostToUi::ThemeChanged { theme } => {
                                    current_config.theme = theme.clone();
                                    cx.update(|app| {
                                        theme::apply_component_theme(&theme, None, app);
                                    });
                                    let _ = theme_tx_open.send(theme.clone());
                                    if let Some(h) = home {
                                        let _ = cx.update(|app| {
                                            let _ = h.update(app, |anyview, window, app2| {
                                                if let Ok(view) = anyview
                                                    .downcast::<home::HomeWindowView>()
                                                {
                                                    view.update(app2, |v, cx2| {
                                                        v.set_theme(theme.clone(), window, cx2)
                                                    });
                                                }
                                            });
                                        });
                                    }
                                }
                                HostToUi::WindowControlsChanged { style } => {
                                    current_config.window_controls = style;
                                    let _ = window_controls_tx_open.send(style);
                                }
                                HostToUi::ResultLimitChanged { limit } => {
                                    current_config.result_limit = limit;
                                    if let Some(h) = handle {
                                        let _ = cx.update(|app| {
                                            let _ = h.update(app, |anyview, _, app2| {
                                                if let Ok(view) = anyview.downcast::<PanelView>() {
                                                    view.update(app2, |v, cx2| {
                                                        v.set_result_limit(limit, cx2)
                                                    });
                                                }
                                            });
                                        });
                                    }
                                }
                                HostToUi::ShowRecentChanged { enabled } => {
                                    current_config.show_recent = enabled;
                                    if let Some(h) = handle {
                                        dispatch_panel_event(
                                            cx,
                                            h,
                                            HostToUi::ShowRecentChanged { enabled },
                                        );
                                    }
                                }
                                HostToUi::AutoPasteChanged { window } => {
                                    current_config.autopaste = window;
                                    if let Some(h) = handle {
                                        dispatch_panel_event(
                                            cx,
                                            h,
                                            HostToUi::AutoPasteChanged { window },
                                        );
                                    }
                                }
                                HostToUi::AutoClearChanged { window } => {
                                    current_config.autoclear = window;
                                    if let Some(h) = handle {
                                        dispatch_panel_event(
                                            cx,
                                            h,
                                            HostToUi::AutoClearChanged { window },
                                        );
                                    }
                                }
                                HostToUi::HomeSnapshot {
                                    request_id,
                                    snapshot,
                                } => {
                                    if let Some(h) = home {
                                        dispatch_home_event(
                                            cx,
                                            h,
                                            home::HomeEvent::Snapshot {
                                                request_id,
                                                snapshot,
                                            },
                                        );
                                    }
                                }
                                HostToUi::HomeSnapshotFailed { request_id, message } => {
                                    if let Some(h) = home {
                                        dispatch_home_event(
                                            cx,
                                            h,
                                            home::HomeEvent::SnapshotFailed {
                                                request_id,
                                                message,
                                            },
                                        );
                                    }
                                }
                                HostToUi::SettingsChanged { namespace } => {
                                    if let Some(h) = home {
                                        dispatch_home_event(
                                            cx,
                                            h,
                                            home::HomeEvent::SettingsChanged {
                                                namespace,
                                            },
                                        );
                                    }
                                }
                                HostToUi::InvocationCompleted {
                                    invocation_id,
                                    outcome,
                                    plugin_icon,
                                } => {
                                    if home_active_result_target(home_active, invocation_id) {
                                        home_active = None;
                                        if let Some(h) = home {
                                            dispatch_home_event(
                                                cx,
                                                h,
                                                home::HomeEvent::InvocationCompleted {
                                                    invocation_id,
                                                    outcome,
                                                },
                                            );
                                        }
                                    } else if let Some(h) = handle {
                                        dispatch_panel_event(
                                            cx,
                                            h,
                                            HostToUi::InvocationCompleted {
                                                invocation_id,
                                                plugin_icon,
                                                outcome,
                                            },
                                        );
                                    }
                                }
                                HostToUi::SurfaceOpened {
                                    from_session_id,
                                    surface_id,
                                    open,
                                } => {
                                    // 工厂没注册：仍按会话打开（面板/独立窗渲染「页面不可用」），
                                    // 只把「找不到」这个事实发出去，怎么提示由守护进程决定。
                                    if native_surfaces
                                        .lookup(
                                            open.plugin_id.as_deref().unwrap_or_default(),
                                            &surface_id,
                                        )
                                        .is_none()
                                    {
                                        let _ = host_tx_open.send(UiToHost::SurfaceNotFound {
                                            plugin_id: open.plugin_id.clone(),
                                            surface_id: surface_id.clone(),
                                        });
                                    }
                                    if from_session_id.is_none()
                                        && home_active.is_some()
                                    {
                                        // 主页动作首开 Surface：走独立 Surface 窗口，主页不动。
                                        home_active = None;
                                        let payload = detach_payload_from_surface(open);
                                        let session_id = payload.session_id;
                                        match cx.update(|app| {
                                            open_detached_window(
                                                app,
                                                payload,
                                                current_config.theme.clone(),
                                                current_config.window_controls,
                                                close_tx.clone(),
                                                host_tx_open.clone(),
                                                detach_seq,
                                                std::sync::Arc::clone(&native_surfaces),
                                            )
                                        }) {
                                            Ok(h) => {
                                                if let Some(session_id) = session_id {
                                                    detached.push((session_id, h));
                                                }
                                                detach_seq += 1;
                                                mem_trace("home_surface_detached_opened");
                                            }
                                            Err(err) => {
                                                eprintln!(
                                                    "flick: failed to open detached window: {err}"
                                                );
                                            }
                                        }
                                    } else if let Some(h) = handle {
                                        dispatch_panel_event(
                                            cx,
                                            h,
                                            HostToUi::SurfaceOpened {
                                                from_session_id,
                                                surface_id,
                                                open,
                                            },
                                        );
                                        mem_trace("panel_surface_opened");
                                    }
                                }
                                other => {
                                    if let Some(h) = handle {
                                        dispatch_panel_event(cx, h, other);
                                    }
                                }
                            }
                        }
                        maybe = detach_rx.recv() => {
                            if let Some((payload, theme)) = maybe {
                                let session_id = payload.session_id;
                                match cx.update(|app| {
                                    open_detached_window(
                                        app,
                                        payload,
                                        theme,
                                        current_config.window_controls,
                                        close_tx.clone(),
                                        host_tx_open.clone(),
                                        detach_seq,
                                        std::sync::Arc::clone(&native_surfaces),
                                    )
                                }) {
                                    Ok(h) => {
                                        if let Some(session_id) = session_id {
                                            detached.push((session_id, h));
                                        }
                                        detach_seq += 1;
                                    }
                                    Err(err) => {
                                        eprintln!("flick: failed to open detached window: {err}");
                                    }
                                }
                            }
                        }
                        maybe = close_rx.recv() => {
                            if let Some(handle) = maybe {
                                detached.retain(|(_, h)| *h != handle);
                                close_window(cx, handle);
                            }
                        }
                        maybe = theme_rx.recv() => {
                            if let Some(theme) = maybe {
                                current_config.theme = theme.clone();
                                if let Some(h) = handle {
                                    let _ = cx.update(|app| {
                                        let _ = h.update(app, |anyview, _, app2| {
                                            if let Ok(view) = anyview.downcast::<PanelView>() {
                                                view.update(app2, |v, cx2| v.set_theme(theme.clone(), cx2));
                                            }
                                        });
                                    });
                                }
                                // 广播到所有独立窗口；顺带剪除已失效句柄（例如被 WM 以
                                // Alt+F4 销毁的窗口），避免 `detached` 永久累积死句柄。
                                let mut live = Vec::with_capacity(detached.len());
                                for (sid, h) in detached.drain(..) {
                                    let ok = cx.update(|app| {
                                        h.update(app, |anyview, _, app2| {
                                            if let Ok(view) =
                                                anyview.downcast::<DetachedSurfaceView>()
                                            {
                                                view.update(app2, |v, cx2| v.set_theme(theme.clone(), cx2));
                                            }
                                        })
                                        .is_ok()
                                    });
                                    if ok {
                                        live.push((sid, h));
                                    }
                                }
                                detached = live;
                            }
                        }
                        maybe = window_controls_rx.recv() => {
                            if let Some(style) = maybe {
                                let mut live = Vec::with_capacity(detached.len());
                                for (sid, h) in detached.drain(..) {
                                    let ok = cx.update(|app| {
                                        h.update(app, |anyview, _, app2| {
                                            if let Ok(view) =
                                                anyview.downcast::<DetachedSurfaceView>()
                                            {
                                                view.update(app2, |v, cx2| {
                                                    v.set_window_controls(style, cx2)
                                                });
                                            }
                                        })
                                        .is_ok()
                                    });
                                    if ok {
                                        live.push((sid, h));
                                    }
                                }
                                detached = live;
                                if let Some(h) = home {
                                    let _ = cx.update(|app| {
                                        let _ = h.update(app, |anyview, _, app2| {
                                            if let Ok(view) = anyview
                                                .downcast::<home::HomeWindowView>(
                                            )
                                            {
                                                view.update(app2, |v, cx2| {
                                                    v.set_window_controls(style, cx2)
                                                });
                                            }
                                        });
                                    });
                                }
                            }
                        }
                        _ = hide_rx.recv() => {
                            // 失焦等视图自发隐藏：在窗口更新帧之外统一销毁窗口。
                            if let Some(h) = handle.take() {
                                close_window(cx, h);
                            }
                        }
                        maybe = home_rx.recv() => {
                            if let Some(req) = maybe {
                                cx.update(|app| {
                                    ensure_home_window(
                                        app,
                                        &mut home,
                                        req.tab,
                                        host_tx_open.clone(),
                                        home_active_tx.clone(),
                                        home_close_tx_open.clone(),
                                        current_config.window_controls,
                                        current_config.theme.clone(),
                                    );
                                });
                                // 打开主页时隐藏搜索面板；关闭主页不恢复面板。
                                hide_panel_if_open(cx, &mut handle);
                            }
                        }
                        maybe = home_active_rx.recv() => {
                            if let Some(id) = maybe {
                                home_active = Some(id);
                            }
                        }
                        _ = home_close_rx.recv() => {
                            // 显式关闭主页（面板内 Esc / 关闭按钮）：销毁窗口，不回开搜索面板。
                            if let Some(h) = home.take() {
                                close_window(cx, h);
                            }
                        }
                    }
                }

                // 通道关闭（daemon 退出）：结束应用事件循环。
                cx.update(|app| app.quit());
            })
            .detach();
        });
}

// 注意：不要 `use super::*`——会把 gpui 的 `test` 宏带进作用域，令内置
// `#[test]` 解析到 gpui 宏而递归爆栈（同 detached.rs 测试模块的处理）。
#[cfg(test)]
mod tests {
    use crate::{detach_payload_from_surface, home_active_result_target};
    use flick_domain::InvocationId;

    /// 构造一个最简 `SurfaceOpen`。
    fn sample_surface_open() -> flick_domain::SurfaceOpen {
        flick_domain::SurfaceOpen {
            surface_id: "info".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            needs_search: false,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            geometry: None,
            footer: false,
        }
    }

    #[test]
    fn home_active_result_target_matches_only_active_invocation() {
        let active = InvocationId::new();
        let other = InvocationId::new();
        assert!(home_active_result_target(Some(active), active));
        assert!(!home_active_result_target(Some(active), other));
        assert!(!home_active_result_target(None, active));
    }

    #[test]
    fn detach_payload_from_surface_keeps_origin_and_placeholder() {
        let mut open = sample_surface_open();
        open.plugin_id = Some("clock".into());
        open.from_plugin_id = Some("clock".into());
        open.from_surface_id = Some("index".into());
        open.search_placeholder = Some("输入城市名".into());
        open.needs_search = true;
        open.params.insert("city".into(), "上海".into());

        let payload = detach_payload_from_surface(open);
        assert!(payload.session_id.is_some());
        assert_eq!(payload.surface_id, "info");
        assert_eq!(payload.plugin_id.as_deref(), Some("clock"));
        assert_eq!(payload.from_plugin_id.as_deref(), Some("clock"));
        assert_eq!(payload.from_surface_id.as_deref(), Some("index"));
        assert_eq!(payload.search_placeholder.as_deref(), Some("输入城市名"));
        assert!(payload.needs_search);
        assert_eq!(payload.params.get("city").map(String::as_str), Some("上海"));
    }
}
