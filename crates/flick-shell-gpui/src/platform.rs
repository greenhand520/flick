//! 平台实现组装点：本二进制只消费 screen / host_info，其余能力给最小实现。

use std::sync::Arc;

use flick_platform::shortcut::IntentSink;
use flick_platform::{Platform, ScreenGeometry};

/// 组装当前平台的运行能力。
pub fn platform() -> Arc<Platform> {
    #[cfg(target_os = "linux")]
    {
        use flick_platform_linux::{LinuxHostInfo, LinuxScreen};

        Arc::new(Platform {
            shortcuts: Arc::new(flick_platform::shortcut::ShortcutAdapter::new(Arc::new(
                NoopIntentSink,
            ))),
            screen: Arc::new(LinuxScreen),
            tray: Arc::new(NoopTray),
            notifier: Arc::new(NoopNotifier),
            host_info: Arc::new(LinuxHostInfo),
            session: Arc::new(NoopSessionProbe),
            gpu: Arc::new(NoopGpuSelector),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        compile_error!("flick-shell-gpui: 缺少当前平台的 adapter 实现")
    }
}

/// 独立 demo 不接收宿主意图。
struct NoopIntentSink;

impl IntentSink for NoopIntentSink {
    fn send_intent(&self, _intent: flick_domain::UiIntent) {}
}

/// 通知由 daemon 负责，外壳不需要托盘。
struct NoopTray;

impl flick_platform::TrayService for NoopTray {
    fn spawn(
        &self,
        _events: tokio::sync::mpsc::UnboundedSender<flick_platform::TrayEvent>,
    ) -> Result<(), flick_platform::TrayError> {
        Err(flick_platform::TrayError::Disabled)
    }
}

struct NoopNotifier;

impl flick_platform::Notifier for NoopNotifier {
    fn notify(&self, _body: &str) -> bool {
        false
    }
}

struct NoopSessionProbe;

impl flick_platform::SessionDiagnosticsProvider for NoopSessionProbe {
    fn probe_session(&self) -> flick_platform::SessionDiagnostics {
        flick_platform::SessionDiagnostics {
            session_type: flick_platform::SessionType::Unknown,
            wayland_display: flick_platform::Presence::Missing,
            runtime_dir: flick_platform::Presence::Missing,
            session_bus: flick_platform::Presence::Missing,
            current_desktop: flick_platform::ValueOrMissing::Missing,
        }
    }

    fn is_wayland_session(&self) -> bool {
        false
    }
}

struct NoopGpuSelector;

impl flick_platform::GpuSelector for NoopGpuSelector {
    fn apply_gpu_selection(&self) -> flick_platform::GpuSelection {
        flick_platform::GpuSelection {
            vendor: None,
            source: flick_platform::SelectionSource::Fallback,
            applied: false,
            notes: Vec::new(),
            env: Vec::new(),
        }
    }
}

/// 未注入时的显示器几何空实现（独立 demo 使用）。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopScreenGeometry;

impl ScreenGeometry for NoopScreenGeometry {
    fn monitors(&self) -> Vec<flick_platform::MonitorRect> {
        Vec::new()
    }
    fn primary_monitor(&self) -> Option<flick_platform::MonitorRect> {
        None
    }
    fn pointer_monitor(&self) -> Option<flick_platform::MonitorRect> {
        None
    }
    fn monitor_at(&self, _x: f64, _y: f64) -> Option<flick_platform::MonitorRect> {
        None
    }
    fn monitor_with_origin(&self, _x: f64, _y: f64) -> Option<flick_platform::MonitorRect> {
        None
    }
    fn cursor_position(&self) -> Option<(f64, f64)> {
        None
    }
}
