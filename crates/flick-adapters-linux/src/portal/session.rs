//! 会话与事件消费者生命周期：打开/列出、绑定代次校验与错误落账。

use super::adapter::PortalShortcutAdapter;
use super::state::{abort_and_join, shutdown_error};
use crate::session::{ShortcutError, toggle_search_shortcut_id};
use crate::shortcut_state::{PortalDiagnosticError, PortalSnapshot, ShortcutState};

impl PortalShortcutAdapter {
    pub(super) async fn ensure_running(&self) -> Result<(), ShortcutError> {
        if self.lifecycle.is_cancelled() || self.state.lock().await.shutting_down {
            return Err(shutdown_error());
        }
        Ok(())
    }

    /// 仅在持有 `operation_lock` 时调用。
    pub(super) async fn invalidate_pending_recovery_locked(&self) {
        let task = {
            let mut inner = self.state.lock().await;
            inner.recovery_generation = inner.recovery_generation.wrapping_add(1);
            inner.recovery_scheduled = false;
            inner.recovery_task.take()
        };
        abort_and_join(task).await;
    }

    /// 仅在持有 `operation_lock` 时调用。
    pub(super) async fn ensure_event_consumer_locked(&self) -> Result<(), ShortcutError> {
        let mut inner = self.state.lock().await;
        if inner.event_consumer_started {
            return Ok(());
        }
        if self.lifecycle.is_cancelled() || inner.shutting_down {
            return Err(shutdown_error());
        }

        let Some(mut receiver) = self.client.take_event_receiver() else {
            let error = ShortcutError::Internal {
                message: "Portal client event receiver was already taken".into(),
            };
            inner.state = ShortcutState::Error {
                operation: "EventSubscription".into(),
                message: error.diagnostic_message(),
            };
            inner.last_error = Some(PortalDiagnosticError {
                operation: "EventSubscription".into(),
                category: error.category().into(),
                message: error.diagnostic_message(),
            });
            return Err(error);
        };

        inner.event_consumer_started = true;
        drop(inner);

        let adapter = self.clone();
        let cancellation = self.lifecycle.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancellation.cancelled() => break,
                    event = receiver.recv() => match event {
                        Some(event) => adapter.handle_portal_event(event).await,
                        None => break,
                    },
                }
            }
        });

        // `operation_lock` 仍被持有，因此关闭操作无法观察到
        // “先生成后注册”的窗口期。
        self.state.lock().await.event_task = Some(task);
        Ok(())
    }

    pub(super) async fn open_session_and_list(&self) -> Result<PortalSnapshot, ShortcutError> {
        let session_generation = {
            let mut inner = self.state.lock().await;
            if self.lifecycle.is_cancelled() || inner.shutting_down {
                return Err(shutdown_error());
            }
            inner.session_generation = inner.session_generation.wrapping_add(1);
            inner.session_active = false;
            inner.active_portal_session_id = None;
            inner.session_generation
        };

        let list_result = tokio::select! {
            _ = self.lifecycle.cancelled() => return Err(shutdown_error()),
            result = self.client.open_session_and_list() => result,
        };

        match list_result {
            Ok(session) => {
                let has_toggle_search = session
                    .bindings
                    .iter()
                    .any(|binding| binding.id == toggle_search_shortcut_id());
                let published = {
                    let mut inner = self.state.lock().await;
                    if self.lifecycle.is_cancelled()
                        || !inner.session_is_current(session_generation)
                    {
                        false
                    } else {
                        inner.state = if has_toggle_search {
                            ShortcutState::Bound
                        } else {
                            ShortcutState::Unconfigured
                        };
                        inner.session_active = true;
                        inner.shortcut_count = session.bindings.len() as u32;
                        inner.bindings = session.bindings.clone();
                        inner.active_portal_session_id = Some(session.id);
                        inner.reconnect_attempt = None;
                        inner.bind_attempted_in_current_session = false;
                        true
                    }
                };
                if !published {
                    self.client.close_session().await;
                    return Err(ShortcutError::SessionError {
                        reason: "Portal session changed while listing shortcuts".into(),
                    });
                }

                let buffered_events = tokio::select! {
                    _ = self.lifecycle.cancelled() => {
                        self.client.close_session().await;
                        return Err(shutdown_error());
                    }
                    result = self.client.activate_session_events(session.id) => result,
                };
                let buffered_events = match buffered_events {
                    Ok(events) => events,
                    Err(error) => {
                        self.record_error_for_session(
                            "ActivateSessionEvents",
                            &error,
                            session_generation,
                            true,
                        )
                        .await;
                        self.client.close_session().await;
                        return Err(error);
                    }
                };

                // 在上面的状态/id 发布之前，转发一直被门控。
                // 当本生命周期操作仍持有 `operation_lock` 时，处理订阅流
                // 已观察到的所有事件，这样发布前的关闭就不会以瞬时的
                // Bound/Unconfigured 结果逃逸出去。
                for event in buffered_events {
                    self.handle_portal_event_while_operation_locked(event).await;
                }

                let snapshot = {
                    let inner = self.state.lock().await;
                    if self.lifecycle.is_cancelled()
                        || !inner.session_is_current(session_generation)
                        || !inner.session_active
                        || inner.active_portal_session_id != Some(session.id)
                    {
                        None
                    } else {
                        Some(inner.snapshot())
                    }
                };
                if let Some(snapshot) = snapshot {
                    Ok(snapshot)
                } else {
                    self.client.close_session().await;
                    Err(ShortcutError::SessionError {
                        reason: "Portal session closed while activating shortcut events".into(),
                    })
                }
            }
            Err(error) => {
                self.record_error_for_session(
                    "CreateSession/ListShortcuts",
                    &error,
                    session_generation,
                    true,
                )
                .await;
                Err(error)
            }
        }
    }

    pub(super) async fn bind_session_is_current(&self, generation: u64) -> bool {
        let inner = self.state.lock().await;
        !self.lifecycle.is_cancelled()
            && inner.session_is_current(generation)
            && inner.session_active
    }

    pub(super) async fn record_error_for_session(
        &self,
        operation: &str,
        error: &ShortcutError,
        session_generation: u64,
        deactivate_session: bool,
    ) {
        let message = error.diagnostic_message();
        let mut inner = self.state.lock().await;
        if self.lifecycle.is_cancelled() || !inner.session_is_current(session_generation) {
            return;
        }
        if deactivate_session {
            inner.session_active = false;
            inner.active_portal_session_id = None;
        }
        inner.last_error = Some(PortalDiagnosticError {
            operation: operation.into(),
            category: error.category().into(),
            message: message.clone(),
        });
        inner.state = match error {
            ShortcutError::Unavailable { reason } => ShortcutState::Unavailable {
                reason: reason.clone(),
            },
            ShortcutError::UserCancelled => ShortcutState::Denied,
            _ => ShortcutState::Error {
                operation: operation.into(),
                message,
            },
        };
    }
}
