//! 插件作者侧的界面实现库：Surface 长什么样、怎么开窗、怎么活。
//!
//! 插件进程与本进程内的 runtime 用的是**同一份**视图，差别只在它手里那份
//! `SurfaceHost` 背后接的是本地事件还是 IPC 通道——「谁画」是同一个答案，
//! 「跟谁说话」才分岔。
//!
//! 依赖方向是「插件 → 本 crate → 协议 + gpui」，宿主不会反过来被插件的组件绑住。

pub mod deferred_host;
pub mod detached;
pub mod footer;
pub mod registry;
pub mod theme;
pub mod title_bar;
pub mod window;
pub mod window_controls;

pub use flick_plugin_protocol::SurfaceCommand;
pub use flick_plugin_ui::fonts::{ui_font_family, ui_mono_font_family};
pub use flick_plugin_ui::icon::{is_svg_bytes, plugin_icon_bytes};
pub use deferred_host::{DeferredHost, ExecutorFn, NativeSurfaceHost};
// 窗口框架的词汇统一从 `flick_plugin_ui` 来，这里只转出，方便插件侧只依赖本 crate。
pub use flick_plugin_ui::window::{FooterSlotKind, SlotPicker, WindowCommand};
pub use flick_plugin_ui::{CommandQueue, SurfaceExecutor, SurfaceSearchEvent, SurfaceQueue};
pub use detached::{DetachedSurfaceView, SurfaceChrome};
pub use footer::render_footer;
pub use registry::{
    BackFn, CloseFn, InputTextFn, NativeSurface, NativeSurfaceFactory, NativeSurfaceInit,
    NavigateFn, NoticeFn, ResizeFn, SurfaceSearchHandler, lookup_factory, register_factory,
};

use gpui_kit::Rgba;

/// 把 `(r,g,b,a)` 四元组转换为 gpui `Rgba`。
///
/// 纯算术：这个 crate 只该看见协议、尺寸口径与 gpui。
pub fn col(color: impl Into<(u8, u8, u8, u8)>) -> Rgba {
    let (r, g, b, a) = color.into();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}
