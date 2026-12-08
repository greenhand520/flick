//! 会话环境诊断的跨平台契约。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDiagnostics {
    pub session_type: SessionType,
    pub wayland_display: Presence,
    pub runtime_dir: Presence,
    pub session_bus: Presence,
    pub current_desktop: ValueOrMissing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionType {
    Wayland,
    X11,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Presence {
    Present,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ValueOrMissing {
    Value(String),
    Missing,
}

pub trait SessionDiagnosticsProvider: Send + Sync {
    fn probe_session(&self) -> SessionDiagnostics;
    fn is_wayland_session(&self) -> bool;
}

/// 无头模式等不需要会话探测的场景使用的空实现。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopSessionProbe;

impl SessionDiagnosticsProvider for NoopSessionProbe {
    fn probe_session(&self) -> SessionDiagnostics {
        SessionDiagnostics {
            session_type: SessionType::Unknown,
            wayland_display: Presence::Missing,
            runtime_dir: Presence::Missing,
            session_bus: Presence::Missing,
            current_desktop: ValueOrMissing::Missing,
        }
    }

    fn is_wayland_session(&self) -> bool { false }
}
