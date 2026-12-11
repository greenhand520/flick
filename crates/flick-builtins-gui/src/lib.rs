//! 内置插件的 GPUI 原生 Surface 实现。
//!
//! 只在 GUI 侧启用；声明式实现仍在 `flick-builtins`，供 daemon/CLI 使用。

pub mod emoji;
pub mod file_search;
pub mod recent;
pub mod symbol;
pub(crate) mod symbol_shared;
pub mod web_favorite;

use flick_plugin_surface::NativeSurfaceRegistry;

/// 注册全部内置原生工厂；由宿主在启动时调用。
pub fn register_native(registry: &mut NativeSurfaceRegistry) {
    emoji::register(registry);
    symbol::register(registry);
    web_favorite::register(registry);
    file_search::register(registry);
}
