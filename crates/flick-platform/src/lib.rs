//! 平台无关的契约、类型与快捷键状态机。
//!
//! 本 crate 不依赖 ashpd / zbus / ksni / resvg，也不按 target_os 组装实现；
//! 组装由消费方二进制的 `platform.rs` 完成。

use std::sync::Arc;

pub mod assets;
pub mod diagnostics;
pub mod gpu;
pub mod host;
pub mod notification;
pub mod plugin_platform;
pub mod screen;
pub mod shortcut;
pub mod tray;
pub mod url;

pub use diagnostics::{
    NoopSessionProbe, Presence, SessionDiagnostics, SessionDiagnosticsProvider, SessionType,
    ValueOrMissing,
};
pub use gpu::{GpuSelection, GpuSelector, GpuVendor, SelectionSource};
pub use host::{HostInfoCollector, NoopHostInfoCollector};
pub use notification::{NoopNotifier, Notifier};
pub use plugin_platform::PluginPlatformFacade;
pub use url::{SystemUrlOpener, UrlOpener, open_url, open_url_with};
pub use screen::{MonitorRect, NoopScreenGeometry, ScreenGeometry};
pub use tray::{
    MenuItemSpec, TrayError, TrayEvent, TrayService, argb_from_rgba, map_menu_click, menu_spec,
    tray_enabled,
};

pub use flick_domain::PluginPlatform;

/// 消费方注入的能力集合。
#[derive(Clone)]
pub struct Platform {
    pub shortcuts: Arc<dyn shortcut::ShortcutService>,
    pub screen: Arc<dyn ScreenGeometry>,
    pub tray: Arc<dyn TrayService>,
    pub notifier: Arc<dyn Notifier>,
    pub host_info: Arc<dyn HostInfoCollector>,
    pub session: Arc<dyn SessionDiagnosticsProvider>,
    pub gpu: Arc<dyn GpuSelector>,
}

#[deprecated(note = "use flick_platform::shortcut instead")]
pub use shortcut as session;
#[deprecated(note = "use flick_platform::shortcut::state instead")]
pub use shortcut::state as shortcut_state;
