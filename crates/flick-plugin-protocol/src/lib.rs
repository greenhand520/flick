//! 插件 ↔ 宿主的协议层：纯数据、纯 trait，**不依赖 gpui**。
//!
//! 拆出来是为了让独立进程的插件不必为了几个协议常量去链接 gpui-kit，也让
//! `flick-plugin-ipc` 能只依赖它，而不把 gpui 拖进 daemon 的依赖图。

pub mod command;
pub mod footer;
pub mod host;
pub mod style;

pub use command::SurfaceCommand;
pub use footer::{FooterSlot, FooterTone, SurfaceFooter};
pub use host::{
    HostCall, NoopSurfaceHost, OpenSurface, SurfaceCaller, SurfaceHost, SurfacePlacementMode,
};
pub use style::SurfaceStyle;
