//! 打开一个「Surface 窗口」：置顶浮层，或普通可移动窗口。
//!
//! 宿主与插件进程都走这里，所以「窗口长什么样、怎么置顶、置顶失败怎么办」
//! 只有一个答案。两种形态来自 [`SurfacePlacementMode`]：
//!
//! - [`SurfacePlacementMode::Panel`] —— 置顶。优先用 Wayland 的
//!   `wlr-layer-shell`（`Layer::Overlay`）铺满整块屏；合成器不支持时
//!   （GNOME/Mutter 就不支持）回退成一扇最大化、透明的普通窗口。
//! - [`SurfacePlacementMode::Window`] —— 普通可移动窗口，带自绘标题栏。
//!
//! 回退判断靠 [`LayerShellNotSupportedError`]：gpui 在 `open_window` 时把它
//! 装进 `anyhow::Error` 返回，`downcast_ref` 一下就能分辨「不支持」和「真出错」。

use std::sync::atomic::{AtomicBool, Ordering};

use flick_domain::APP_ID;
use flick_plugin_protocol::SurfacePlacementMode;
use gpui_kit::layer_shell::{
    Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
};
use gpui_kit::*;

use crate::theme;

/// 「layer-shell 不可用」这条 warn 只打一次。
///
/// 面板每次唤出都会开窗，重复 warn 会把日志刷满。
static LAYER_SHELL_WARNED: AtomicBool = AtomicBool::new(false);

/// 一扇 Surface 窗口的构造参数。
///
/// 只放「跟窗口有关」的东西；画面内容由调用方在自己的 `open_window` 闭包里
/// 决定，本模块不碰视图。
#[derive(Debug, Clone, Copy)]
pub struct SurfaceWindowSpec {
    /// 想要的落点与尺寸（逻辑像素）。`Panel` 形态下由合成器铺满，只有回退路径用得到。
    pub bounds: Bounds<Pixels>,
    /// 窗口形态。
    pub placement: SurfacePlacementMode,
    /// 用户能否拖动 / 缩放这扇窗（`Panel` 恒为 false）。
    pub resizable: bool,
}

impl SurfaceWindowSpec {
    /// 置顶浮层：铺满 `bounds` 所在的屏，不可移动、不可缩放。
    pub fn panel(bounds: Bounds<Pixels>) -> Self {
        Self {
            bounds,
            placement: SurfacePlacementMode::Panel,
            resizable: false,
        }
    }

    /// 普通可移动窗口。
    pub fn window(bounds: Bounds<Pixels>, resizable: bool) -> Self {
        Self {
            bounds,
            placement: SurfacePlacementMode::Window,
            resizable,
        }
    }
}

/// 在给定屏幕几何上算出 [`SurfaceWindowSpec`]。
///
/// 宿主与插件进程都用这一份：宿主有自己的显示器探针，插件进程只能问
/// [`flick_platform::ScreenGeometry`]，但「独立窗口落在哪、多大」的算法必须
/// 是同一个，否则同一扇窗在两个进程里会出现在不同位置。
///
/// `index` 是这扇窗在同类窗口中的序号，用于级联错开。
pub fn surface_window_spec(
    screen: &dyn flick_platform::ScreenGeometry,
    index: usize,
    needs_search: bool,
    geometry: Option<flick_domain::SurfacePosition>,
    footer: bool,
) -> SurfaceWindowSpec {
    let display = screen
        .pointer_monitor()
        .or_else(|| screen.primary_monitor())
        .or_else(|| screen.monitors().into_iter().next());
    let cursor = screen.cursor_position().map(|(x, y)| (x as f32, y as f32));
    let (x, y, width, height) = match display {
        Some(monitor) => {
            let display = (
                monitor.x as f32,
                monitor.y as f32,
                monitor.width as f32,
                monitor.height as f32,
            );
            crate::detached::detached_bounds(display, cursor, index, needs_search, geometry, footer)
        }
        // 没有显示器信息（无头环境、探针未注入）：退化为居中偏上的常见尺寸。
        None => {
            let (width, height) =
                crate::detached::detached_size(needs_search, geometry, footer, 1920.0, 1080.0);
            (0.0, 120.0, width, height)
        }
    };
    SurfaceWindowSpec::window(
        Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
        true,
    )
}

/// 打开一扇 Surface 窗口，返回窗口句柄。
///
/// `build` 产出的实体成为这扇窗的根视图。它被声明为 `Fn` 而不是 `FnOnce`：
/// gpui 的 `open_window` 无论成功失败都会先调用它，layer-shell 失败后的回退
/// 需要**再调一次**，所以闭包里不能有「只能移动一次」的状态。
///
/// `Panel` 形态会先试 layer-shell，合成器不支持时**同一次调用内**回退到普通
/// 最大化窗口——调用方不需要自己处理两种情况。
pub fn open_surface_window<V: 'static>(
    cx: &mut App,
    spec: SurfaceWindowSpec,
    build: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
) -> anyhow::Result<AnyWindowHandle>
where
    V: Render,
{
    match spec.placement {
        SurfacePlacementMode::Panel => open_panel(cx, spec.bounds, build),
        SurfacePlacementMode::Window => {
            let options = window_options(spec.bounds, spec.resizable);
            cx.open_window(options, build).map(Into::into)
        }
    }
}

/// 置顶浮层：先 layer-shell，再回退。
fn open_panel<V: 'static>(
    cx: &mut App,
    bounds: Bounds<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
) -> anyhow::Result<AnyWindowHandle>
where
    V: Render,
{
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
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };

    // `build` 是 `Fn`：`open_window` 会拿走它，回退时还要再用一次。
    // 用 `&build` 传（gpui 接受 `impl FnOnce`，而 `&F where F: Fn` 也是 `FnOnce`）。
    match cx.open_window(options, &build) {
        Ok(handle) => Ok(handle.into()),
        Err(err) if err.downcast_ref::<LayerShellNotSupportedError>().is_some() => {
            if !LAYER_SHELL_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    error = %err,
                    "合成器不支持 wlr-layer-shell，回退为普通最大化透明窗口"
                );
            }
            // 注意：`open_window` **总是**先调用构造闭包再建窗（gpui 先
            // `Window::new` 再 `build_root_view`），所以到这里闭包已经被消费。
            // 回退必须用「重新构造」而不是「复用」，这正是本函数收一个
            // `Fn`（可多次调用）而不是 `FnOnce` 的原因。
            Ok(cx
                .open_window(fallback_panel_options(bounds), &build)?
                .into())
        }
        Err(err) => Err(err),
    }
}

/// 不支持 layer-shell 时的退路：普通、最大化、透明窗口。
///
/// 直接以「最大化」状态建窗，而不是请求全屏：Mutter 会把全屏 toplevel 直接
/// 扫描输出、跳过 alpha 混合，透明区域会变黑盖住壁纸；最大化窗口仍走合成器
/// 混合，且最大化/平铺窗口不画阴影，正好没有「阴影边框」。
fn fallback_panel_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        is_resizable: false,
        is_movable: false,
        kind: WindowKind::Normal,
        window_bounds: Some(crate::window::fallback_panel_bounds(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        app_id: Some(APP_ID.into()),
        ..Default::default()
    }
}

/// 回退窗口的落点：优先鼠标所在屏，否则最大化到给定 bounds。
fn fallback_panel_bounds(bounds: Bounds<Pixels>) -> WindowBounds {
    match crate::detached::screen().pointer_monitor() {
        Some(monitor) => WindowBounds::Windowed(Bounds::new(
            point(px(monitor.x as f32), px(monitor.y as f32)),
            size(px(monitor.width as f32), px(monitor.height as f32)),
        )),
        None => WindowBounds::Maximized(bounds),
    }
}

/// 普通可移动窗口的选项：透明底、自绘装饰、可拖动。
///
/// 独立 Surface 窗口与插件进程的 `Window` 形态都用这一份。
fn window_options(bounds: Bounds<Pixels>, resizable: bool) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        is_resizable: resizable,
        is_movable: true,
        kind: WindowKind::Normal,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        app_id: Some(APP_ID.into()),
        ..Default::default()
    }
}

/// 每个 Surface 窗口默认的主题与尺寸口径都走共享层那套。
///
/// 这个函数只是把「窗口里画东西要用什么主题」这件事收在一处，避免宿主与插件
/// 各写一遍 `theme::resolve(&ThemeSnapshot::builtin(..))`。
pub fn window_theme(theme: &flick_domain::theme::ThemeSnapshot) -> (theme::UiTheme, theme::Metrics) {
    theme::resolve(theme)
}

#[cfg(test)]
mod tests {
    // 不 `use super::*`：`gpui_kit` 会把 gpui 的 `test` 宏带进作用域，
    // 通配导入会让 `#[test]` 递归展开到栈溢出。
    use super::{
        SurfaceWindowSpec, fallback_panel_options, window_options,
    };
    use flick_plugin_protocol::SurfacePlacementMode;
    use gpui_kit::{
        Bounds, Pixels, WindowBackgroundAppearance, WindowDecorations, WindowKind, point, px, size,
    };

    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)))
    }

    #[test]
    fn panel_spec_is_never_resizable() {
        // 置顶浮层由合成器铺满，用户拖动或缩放它没有意义。
        assert!(!SurfaceWindowSpec::panel(bounds()).resizable);
        assert_eq!(
            SurfaceWindowSpec::panel(bounds()).placement,
            SurfacePlacementMode::Panel
        );
    }

    #[test]
    fn window_spec_keeps_resizable_flag() {
        assert!(SurfaceWindowSpec::window(bounds(), true).resizable);
        assert!(!SurfaceWindowSpec::window(bounds(), false).resizable);
        assert_eq!(
            SurfaceWindowSpec::window(bounds(), true).placement,
            SurfacePlacementMode::Window
        );
    }

    #[test]
    fn window_options_are_transparent_with_own_decorations() {
        // 两种形态都靠自绘标题栏，系统装饰一出现就会多出一条边框。
        let options = window_options(bounds(), true);
        assert!(matches!(options.kind, WindowKind::Normal));
        assert!(options.is_movable);
        assert!(options.is_resizable);
        assert_eq!(
            options.window_decorations,
            Some(WindowDecorations::Client)
        );
        assert_eq!(
            options.window_background,
            WindowBackgroundAppearance::Transparent
        );
    }

    #[test]
    fn fallback_panel_is_normal_but_not_resizable() {
        let options = fallback_panel_options(bounds());
        assert!(matches!(options.kind, WindowKind::Normal));
        assert!(!options.is_resizable);
        assert!(!options.is_movable);
    }

}
