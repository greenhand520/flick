//! Surface 的视觉骨架（gpui）。**不放窗口逻辑**。
//!
//! 这一层只回答「Surface 长什么样」：卡片、顶栏、底栏三格。开窗、placement 切换、
//! 与插件进程的往返都在 `flick-plugin-ui-gpui`，尺寸口径在
//! `flick-plugin-surface`——三者拼起来才是一个能用的 Surface。

pub mod footer;
pub mod host;
pub mod registry;

pub use footer::render_footer;
pub use host::NativeSurfaceHost;
pub use registry::{
    BackFn, CloseFn, FooterSlotFn, InputTextFn, NativeSurface, NativeSurfaceFactory,
    NativeSurfaceInit, NavigateFn, NoticeFn, ResizeFn, SurfaceSearchEvent, SurfaceSearchHandler,
    lookup_factory, register_factory,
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
