//! 兼容层：插件 UI 契约已迁到 [`flick_plugin_protocol`]。
//!
//! 本 crate 现在只剩 gpui 侧的 `native` 模块；窗口骨架搬完之后整个 crate 会被删除。

#[cfg(feature = "gpui")]
pub mod native;

#[cfg(feature = "gpui")]
pub use native::col;

pub use flick_plugin_protocol::footer::{self, FooterSlot, FooterTone, SurfaceFooter};
pub use flick_plugin_protocol::style::{self, SurfaceStyle};
