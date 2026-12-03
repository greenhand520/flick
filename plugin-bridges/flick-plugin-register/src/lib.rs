//! 外部插件注册入口。
//!
//! `cargo xtask plugins sync` 会重写本文件 `BEGIN/END GENERATED` 之间的生成区，
//! 把每个桥接 crate 导出的插件注册到运行时。未生成时（全新检出）保持空实现，
//! 因此不依赖任何本地插件目录也能通过编译。

use flick_runtime::ActionRuntime;

/// 注册全部外部插件，返回成功注册的数量。
#[allow(unused_mut)]
pub async fn register_all(runtime: &ActionRuntime) -> usize {
    let mut registered = 0usize;
    // BEGIN GENERATED
    for plugin in flick_plugin_bridge_flick_plugin_clipboard::plugins() {
        let plugin_id = plugin.manifest().id;
        match runtime.register_external_plugin(plugin.as_ref()).await {
            Ok(()) => registered += 1,
            Err(error) => tracing::warn!(%plugin_id, ?error, "failed to register external plugin"),
        }
    }
    for plugin in flick_plugin_bridge_flick_plugin_host_info::plugins() {
        let plugin_id = plugin.manifest().id;
        match runtime.register_external_plugin(plugin.as_ref()).await {
            Ok(()) => registered += 1,
            Err(error) => tracing::warn!(%plugin_id, ?error, "failed to register external plugin"),
        }
    }
// END GENERATED
    let _ = runtime;
    registered
}

/// 注册插件声明的原生 GPUI Surface 工厂（需要 `native` feature）。
#[cfg(feature = "native")]
pub fn register_native(registry: &mut flick_ui::native::NativeSurfaceRegistry) {
    let _ = registry;
    // BEGIN GENERATED NATIVE
    for (plugin_id, surface_id, factory) in flick_plugin_bridge_flick_plugin_host_info::native_factories() {
        registry.register(&plugin_id, &surface_id, factory);
    }
// END GENERATED NATIVE
}
