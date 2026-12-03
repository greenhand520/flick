//! 未接入 ashpd 时的占位 [`PortalClient`]。

use crate::portal_client::{PortalClient, PortalEvent, PortalSessionId};
use crate::session::{ShortcutBinding, ShortcutError};
use std::sync::Mutex as StdMutex;
use tokio::sync::mpsc;

/// 故意不工作的客户端，由 [`PortalShortcutAdapter::new`] 使用，
/// 直到 Task 7 将 [`crate::portal_client::AshpdPortalClient`] 接入守护进程。
pub(crate) struct UnavailablePortalClient {
    receiver: StdMutex<Option<mpsc::UnboundedReceiver<PortalEvent>>>,
}

impl UnavailablePortalClient {
    pub(super) fn new() -> Self {
        let (_sender, receiver) = mpsc::unbounded_channel();
        Self {
            receiver: StdMutex::new(Some(receiver)),
        }
    }
}

#[async_trait::async_trait]
impl PortalClient for UnavailablePortalClient {
    async fn open_session_and_list(
        &self,
    ) -> Result<crate::portal_client::PortalSession, ShortcutError> {
        Err(ShortcutError::Unavailable {
            reason: "No Portal client is configured; ashpd integration is pending".into(),
        })
    }

    async fn activate_session_events(
        &self,
        _session_id: PortalSessionId,
    ) -> Result<Vec<PortalEvent>, ShortcutError> {
        Err(ShortcutError::Unavailable {
            reason: "No Portal client is configured; ashpd integration is pending".into(),
        })
    }

    async fn bind_toggle_search(
        &self,
        _preferred_trigger: &str,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        Err(ShortcutError::Unavailable {
            reason: "No Portal client is configured; ashpd integration is pending".into(),
        })
    }

    async fn close_session(&self) {}

    fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<PortalEvent>> {
        self.receiver.lock().unwrap().take()
    }
}
