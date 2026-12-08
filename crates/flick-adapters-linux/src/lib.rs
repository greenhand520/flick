//! Linux 平台适配器：Portal GlobalShortcuts、会话诊断以及
//! 快捷键状态管理。平台无关的类型与契约见 [`flick_platform`]。

pub use flick_platform as platform;

pub mod diagnostics;
pub mod gpu;
pub mod host_info;
pub mod notification;
pub mod portal_client;
pub mod portal_identity;
pub mod screen;
pub mod tray;

pub use diagnostics::LinuxSessionProbe;
pub use gpu::LinuxGpuSelector;
pub use host_info::LinuxHostInfo;
pub use notification::LinuxNotifier;
pub use portal_client::AshpdPortalClient;
pub use screen::LinuxScreen;
pub use tray::LinuxTray;

/// 旧路径兼容；新代码请直接使用 `flick_platform::shortcut`。
#[deprecated(note = "use flick_platform::shortcut instead")]
pub mod session {
    pub use flick_platform::shortcut::*;
}
#[deprecated(note = "use flick_platform::shortcut::state instead")]
pub mod shortcut_state {
    pub use flick_platform::shortcut::state::*;
}
#[deprecated(note = "use flick_platform::shortcut instead")]
pub mod portal {
    pub use flick_platform::shortcut::{
        IntentSink, ShortcutAdapter as PortalShortcutAdapter,
    };
}
