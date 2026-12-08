//! Portal 事件分发：激活转发与掉线进入恢复。

use super::adapter::ShortcutAdapter;
use super::client::ShortcutEvent;
#[cfg(test)]
use super::inner::ProcessedShortcutEvent;
use tracing::debug;

impl ShortcutAdapter {
    pub(super) async fn handle_portal_event(&self, event: ShortcutEvent) {
        self.handle_portal_event_inner(event, false).await;
    }

    /// 处理客户端激活握手返回的事件，此时调用方已持有 `operation_lock`。
    /// 恢复调度不得再次尝试获取该不可重入的锁。
    pub(super) async fn handle_portal_event_while_operation_locked(&self, event: ShortcutEvent) {
        self.handle_portal_event_inner(event, true).await;
    }
    pub(super) async fn handle_portal_event_inner(
        &self,
        event: ShortcutEvent,
        operation_lock_held: bool,
    ) {
        #[cfg(test)]
        let processed_event = ProcessedShortcutEvent::from(&event);

        match event {
            ShortcutEvent::Activated {
                session_id,
                shortcut_id,
                ..
            } => {
                if self.event_matches_active_session(session_id).await {
                    debug!(shortcut_id = %shortcut_id, "Portal shortcut activated");
                    // 激活令牌不会暴露给 Flick UI。
                    self.intent_sink.activate_shortcut(&shortcut_id);
                }
            }
            ShortcutEvent::SessionClosed { session_id } => {
                if operation_lock_held {
                    self.begin_recovery_for_session_while_operation_locked(
                        session_id,
                        "SessionClosed",
                        "session",
                        "Portal session closed",
                    )
                    .await;
                } else {
                    self.begin_recovery_for_session(
                        session_id,
                        "SessionClosed",
                        "session",
                        "Portal session closed",
                    )
                    .await;
                }
            }
            ShortcutEvent::TransportError {
                session_id,
                message,
            } => {
                if operation_lock_held {
                    self.begin_recovery_for_session_while_operation_locked(
                        session_id,
                        "TransportError",
                        "transport",
                        &message,
                    )
                    .await;
                } else {
                    self.begin_recovery_for_session(
                        session_id,
                        "TransportError",
                        "transport",
                        &message,
                    )
                    .await;
                }
            }
        }

        #[cfg(test)]
        self.notify_portal_event_processed(processed_event).await;
    }

    #[cfg(test)]
    pub(super) async fn notify_portal_event_processed(&self, event: ProcessedShortcutEvent) {
        let observer = self.state.lock().await.processed_event_observer.clone();
        if let Some(observer) = observer {
            let _ = observer.send(event);
        }
    }
}
