//! 未接入 ashpd 时的占位 [`ShortcutClient`]。

use super::client::{ShortcutClient, ShortcutEvent, ShortcutSessionId};
use super::{ShortcutBinding, ShortcutError};
use std::sync::Mutex as StdMutex;
use tokio::sync::mpsc;

/// 故意不工作的客户端，由 [`ShortcutAdapter::new`] 使用，
/// 直到消费方二进制注入真实的 ShortcutClient 实现。
pub(crate) struct UnavailableShortcutClient {
    receiver: StdMutex<Option<mpsc::UnboundedReceiver<ShortcutEvent>>>,
}

impl UnavailableShortcutClient {
    pub(super) fn new() -> Self {
        let (_sender, receiver) = mpsc::unbounded_channel();
        Self {
            receiver: StdMutex::new(Some(receiver)),
        }
    }
}

#[async_trait::async_trait]
impl ShortcutClient for UnavailableShortcutClient {
    async fn open_session_and_list(
        &self,
    ) -> Result<super::client::ShortcutSession, ShortcutError> {
        Err(ShortcutError::Unavailable {
            reason: "No Portal client is configured; ashpd integration is pending".into(),
        })
    }

    async fn activate_session_events(
        &self,
        _session_id: ShortcutSessionId,
    ) -> Result<Vec<ShortcutEvent>, ShortcutError> {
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

    fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<ShortcutEvent>> {
        self.receiver.lock().unwrap().take()
    }
}
