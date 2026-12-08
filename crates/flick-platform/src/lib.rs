//! 平台无关的契约、类型与快捷键状态机。
//!
//! 本 crate 不依赖 ashpd / zbus / ksni / resvg，也不按 target_os 组装实现；
//! 组装由消费方二进制的 `platform.rs` 完成。

pub mod assets;
pub mod shortcut;

#[deprecated(note = "use flick_platform::shortcut instead")]
pub use shortcut as session;
#[deprecated(note = "use flick_platform::shortcut::state instead")]
pub use shortcut::state as shortcut_state;
