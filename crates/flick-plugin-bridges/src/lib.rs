//! 外部插件桥接聚合层。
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
// END GENERATED
    let _ = runtime;
    registered
}
