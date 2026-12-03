//! 适配器内部状态、代次判定与测试事件投影。

#[cfg(test)]
use crate::portal_client::PortalEvent;
use crate::portal_client::PortalSessionId;
use crate::session::ShortcutBinding;
use crate::session::ShortcutError;
use crate::shortcut_state::{PortalDiagnosticError, PortalSnapshot, RecoveryBackoff, ShortcutState};
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcessedPortalEventKind {
    Activated,
    SessionClosed,
    TransportError,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProcessedPortalEvent {
    pub(super) session_id: PortalSessionId,
    pub(super) kind: ProcessedPortalEventKind,
}

#[cfg(test)]
impl From<&PortalEvent> for ProcessedPortalEvent {
    fn from(event: &PortalEvent) -> Self {
        match event {
            PortalEvent::Activated { session_id, .. } => Self {
                session_id: *session_id,
                kind: ProcessedPortalEventKind::Activated,
            },
            PortalEvent::SessionClosed { session_id } => Self {
                session_id: *session_id,
                kind: ProcessedPortalEventKind::SessionClosed,
            },
            PortalEvent::TransportError { session_id, .. } => Self {
                session_id: *session_id,
                kind: ProcessedPortalEventKind::TransportError,
            },
        }
    }
}

pub(super) struct PortalInner {
    pub(super) state: ShortcutState,
    pub(super) session_active: bool,
    pub(super) shortcut_count: u32,
    pub(super) last_error: Option<PortalDiagnosticError>,
    pub(super) reconnect_attempt: Option<u32>,
    pub(super) backoff: RecoveryBackoff,
    pub(super) bind_attempted_in_current_session: bool,
    /// 当前会话已注册的快捷键绑定快照，供宿主读取系统真实值。
    pub(super) bindings: Vec<ShortcutBinding>,
    /// 可能影响当前状态的会话的稳定宿主标识。
    pub(super) active_portal_session_id: Option<PortalSessionId>,
    /// 每当会话被打开或失效时都会变化。绑定完成操作必须与此代次匹配，
    /// 才能发布 `Bound` 状态。
    pub(super) session_generation: u64,
    /// 每当安排恢复、手动失效或关闭时都会变化。延迟任务必须先与它匹配，
    /// 才能打开会话。
    pub(super) recovery_generation: u64,
    pub(super) event_consumer_started: bool,
    pub(super) recovery_scheduled: bool,
    pub(super) shutting_down: bool,
    pub(super) event_task: Option<JoinHandle<()>>,
    pub(super) recovery_task: Option<JoinHandle<()>>,
    #[cfg(test)]
    pub(super) processed_event_observer: Option<mpsc::UnboundedSender<ProcessedPortalEvent>>,
}

impl PortalInner {
    pub(super) fn snapshot(&self) -> PortalSnapshot {
        PortalSnapshot {
            state: self.state.clone(),
            session_active: self.session_active,
            shortcut_count: self.shortcut_count,
            last_error: self.last_error.clone(),
            reconnect_attempt: self.reconnect_attempt,
        }
    }

    pub(super) fn session_is_current(&self, generation: u64) -> bool {
        !self.shutting_down && self.session_generation == generation
    }

    pub(super) fn recovery_is_current(&self, generation: u64) -> bool {
        !self.shutting_down && self.recovery_scheduled && self.recovery_generation == generation
    }
}

pub(super) async fn abort_and_join(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
}

pub(super) fn shutdown_error() -> ShortcutError {
    ShortcutError::SessionError {
        reason: "Portal shortcut adapter is shutting down".into(),
    }
}

