//! 自动恢复：使会话失效、退避延迟后重新打开并列出绑定。

use super::adapter::PortalShortcutAdapter;
use crate::shortcut_state::{PortalDiagnosticError, ShortcutState};
use crate::portal_client::PortalSessionId;
use std::{future::Future, pin::Pin};
use tokio::time::sleep;
use tracing::warn;

impl PortalShortcutAdapter {
    pub(super) async fn event_matches_active_session(&self, session_id: PortalSessionId) -> bool {
        let inner = self.state.lock().await;
        !self.lifecycle.is_cancelled()
            && !inner.shutting_down
            && inner.session_active
            && inner.active_portal_session_id == Some(session_id)
    }

    /// 立即使当前会话失效，然后注册一个延迟恢复。正是这个失效操作阻止了
    /// 进行中的绑定稍后发布 `Bound`。
    pub(super) async fn begin_recovery_for_session(
        &self,
        session_id: PortalSessionId,
        operation: &str,
        category: &str,
        message: &str,
    ) {
        let Some(recovery) = self
            .prepare_recovery_for_session(session_id, operation, category, message)
            .await
        else {
            return;
        };

        let _operation = self.operation_lock.lock().await;
        self.schedule_recovery_while_operation_locked(recovery, operation)
            .await;
    }

    /// 当调用方已持有 `operation_lock` 时，用于处理激活握手事件的变体。
    pub(super) async fn begin_recovery_for_session_while_operation_locked(
        &self,
        session_id: PortalSessionId,
        operation: &str,
        category: &str,
        message: &str,
    ) {
        let Some(recovery) = self
            .prepare_recovery_for_session(session_id, operation, category, message)
            .await
        else {
            return;
        };
        self.schedule_recovery_while_operation_locked(recovery, operation)
            .await;
    }

    /// 在一个状态临界区中执行身份检查以及所有对恢复可见的状态变更。
    async fn prepare_recovery_for_session(
        &self,
        session_id: PortalSessionId,
        operation: &str,
        category: &str,
        message: &str,
    ) -> Option<(u64, u32, std::time::Duration)> {
        let mut inner = self.state.lock().await;
        if self.lifecycle.is_cancelled()
            || inner.shutting_down
            || inner.recovery_scheduled
            || !inner.session_active
            || inner.active_portal_session_id != Some(session_id)
        {
            return None;
        }

        let attempt = inner.reconnect_attempt.map_or(0, |current| current + 1);
        let delay = inner.backoff.delay_for_attempt(attempt);
        inner.session_generation = inner.session_generation.wrapping_add(1);
        inner.recovery_generation = inner.recovery_generation.wrapping_add(1);
        let recovery_generation = inner.recovery_generation;
        inner.state = ShortcutState::Recovering { attempt };
        inner.session_active = false;
        inner.active_portal_session_id = None;
        inner.bind_attempted_in_current_session = false;
        inner.reconnect_attempt = Some(attempt);
        inner.last_error = Some(PortalDiagnosticError {
            operation: operation.into(),
            category: category.into(),
            message: message.into(),
        });
        inner.recovery_scheduled = true;
        Some((recovery_generation, attempt, delay))
    }

    /// 仅在持有 `operation_lock` 时调用。
    fn schedule_recovery_while_operation_locked<'a>(
        &'a self,
        (recovery_generation, attempt, delay): (u64, u32, std::time::Duration),
        operation: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if !self.recovery_is_current(recovery_generation).await {
                return;
            }

            warn!(
                attempt,
                delay_secs = delay.as_secs(),
                operation,
                "Portal recovery scheduled"
            );
            let adapter = self.clone();
            let cancellation = self.lifecycle.clone();
            let task = tokio::spawn(async move {
                tokio::select! {
                    _ = cancellation.cancelled() => return,
                    _ = sleep(delay) => {}
                }

                let _operation = adapter.operation_lock.lock().await;
                if !adapter.recovery_is_current(recovery_generation).await {
                    return;
                }

                let result = Box::pin(adapter.open_session_and_list()).await;
                if let Err(error) = result
                    && !adapter.lifecycle.is_cancelled()
                {
                    warn!(
                        error_category = error.category(),
                        "Portal recovery open/list failed"
                    );
                }
                adapter.finish_recovery(recovery_generation).await;
            });

            // `operation_lock` 仍被持有，因此关闭操作无法观察到
            // “先生成后注册”的窗口期。
            let mut inner = self.state.lock().await;
            if inner.recovery_is_current(recovery_generation) && !self.lifecycle.is_cancelled() {
                inner.recovery_task = Some(task);
            } else {
                task.abort();
            }
        })
    }

    pub(super) async fn recovery_is_current(&self, generation: u64) -> bool {
        !self.lifecycle.is_cancelled() && self.state.lock().await.recovery_is_current(generation)
    }

    async fn finish_recovery(&self, generation: u64) {
        let mut inner = self.state.lock().await;
        if inner.recovery_is_current(generation) {
            inner.recovery_scheduled = false;
            inner.recovery_task = None;
        }
    }

}
