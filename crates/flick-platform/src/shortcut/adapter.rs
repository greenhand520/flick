//! [`ShortcutAdapter`]：构造、查询、绑定与关闭。

use super::unavailable::UnavailableShortcutClient;
use super::intent::IntentSink;
#[cfg(test)]
use super::inner::ProcessedShortcutEvent;
use super::inner::{abort_and_join, shutdown_error, ShortcutInner};
use super::client::ShortcutClient;
use super::{ShortcutBinding, ShortcutError, toggle_search_shortcut_id};
use super::state::{PortalDiagnosticError, ShortcutSnapshot, RecoveryBackoff, ShortcutState};
#[cfg(test)]
use tokio::sync::mpsc;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tracing::info;

/// Portal GlobalShortcuts 适配器。
///
/// 它强制实施 Phase 0 的不变量：每个 Portal 会话最多尝试一次绑定；只有显式的
/// 配置命令才能执行绑定；自动恢复仅创建会话并列出快捷键。
#[derive(Clone)]
pub struct ShortcutAdapter {
    pub(super) state: Arc<Mutex<ShortcutInner>>,
    /// 串行化生命周期操作的启动、恢复任务的注册以及关闭。状态互斥锁绝不会在
    /// 等待 Portal 客户端期间被持有。
    pub(super) operation_lock: Arc<Mutex<()>>,
    pub(super) lifecycle: CancellationToken,
    pub(super) intent_sink: Arc<dyn IntentSink>,
    pub(super) client: Arc<dyn ShortcutClient>,
}

impl ShortcutAdapter {
    pub fn new(intent_sink: Arc<dyn IntentSink>) -> Self {
        Self::new_with_client(intent_sink, Arc::new(UnavailableShortcutClient::new()))
    }

    /// 使用注入的平台客户端构造适配器。
    pub fn new_with_client(
        intent_sink: Arc<dyn IntentSink>,
        client: Arc<dyn ShortcutClient>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(ShortcutInner {
                state: ShortcutState::Unavailable {
                    reason: "Portal client is not configured".into(),
                },
                session_active: false,
                shortcut_count: 0,
                last_error: None,
                reconnect_attempt: None,
                backoff: RecoveryBackoff::new(),
                bind_attempted_in_current_session: false,
                bindings: Vec::new(),
                active_portal_session_id: None,
                session_generation: 0,
                recovery_generation: 0,
                event_consumer_started: false,
                recovery_scheduled: false,
                shutting_down: false,
                event_task: None,
                recovery_task: None,
                #[cfg(test)]
                processed_event_observer: None,
            })),
            operation_lock: Arc::new(Mutex::new(())),
            lifecycle: CancellationToken::new(),
            intent_sink,
            client,
        }
    }

    /// 返回操作员可见的快捷键状态。
    pub async fn state(&self) -> ShortcutState {
        self.state.lock().await.state.clone()
    }

    #[cfg(test)]
    pub(super) async fn observe_processed_portal_events(
        &self,
    ) -> mpsc::UnboundedReceiver<ProcessedShortcutEvent> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.state.lock().await.processed_event_observer = Some(sender);
        receiver
    }

    /// 启动一个 Portal 事件消费者，创建会话并列出绑定。
    /// 它绝不打开授权 UI，也不尝试执行绑定。
    pub async fn initialize(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        self.ensure_running().await?;
        self.ensure_event_consumer_locked().await?;
        self.open_session_and_list().await
    }

    /// 使用请求的触发器显式绑定 show-search 快捷键。
    pub async fn configure_search_shortcut(
        &self,
        preferred_trigger: &str,
    ) -> Result<ShortcutBinding, ShortcutError> {
        let spec = ShortcutBinding {
            id: toggle_search_shortcut_id().to_string(),
            description: super::toggle_search_shortcut_description().to_string(),
            preferred_trigger: preferred_trigger.to_string(),
            actual_trigger: None,
        };
        let mut bindings = self.bind_all(vec![spec]).await?;
        Ok(bindings.remove(0))
    }

    /// 在一个 Portal 会话里显式绑定一组快捷键。
    ///
    /// 每个会话最多一次 `BindShortcuts`；返回的绑定必须覆盖全部请求的 id，
    /// 否则视为请求未完成。
    pub async fn bind_all(
        &self,
        specs: Vec<ShortcutBinding>,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let _operation = self.operation_lock.lock().await;
        self.ensure_running().await?;
        self.invalidate_pending_recovery_locked().await;
        self.ensure_event_consumer_locked().await?;

        let needs_fresh_session = {
            let inner = self.state.lock().await;
            inner.bind_attempted_in_current_session || !inner.session_active
        };
        if needs_fresh_session {
            self.open_session_and_list().await?;
        }

        let bind_session_generation = {
            let mut inner = self.state.lock().await;
            if self.lifecycle.is_cancelled() || inner.shutting_down {
                return Err(shutdown_error());
            }
            inner.state = ShortcutState::Configuring;
            // 这必须在等待 Portal 之前完成：即使请求失败，BindShortcuts
            // 对该会话而言也是一次性的。
            inner.bind_attempted_in_current_session = true;
            inner.session_generation
        };

        let bind_result = tokio::select! {
            _ = self.lifecycle.cancelled() => return Err(shutdown_error()),
            result = self.client.bind_shortcuts(&specs) => result,
        };

        if !self.bind_session_is_current(bind_session_generation).await {
            return Err(ShortcutError::SessionError {
                reason: "Portal session closed before shortcut binding completed".into(),
            });
        }

        match bind_result {
            Ok(bindings) => {
                if let Some(missing) = specs
                    .iter()
                    .find(|spec| !bindings.iter().any(|binding| binding.id == spec.id))
                {
                    let error = ShortcutError::RequestEnded {
                        reason: format!(
                            "BindShortcuts response did not include {}",
                            missing.id
                        ),
                    };
                    self.record_error_for_session(
                        "BindShortcuts",
                        &error,
                        bind_session_generation,
                        true,
                    )
                    .await;
                    return Err(error);
                }

                let mut inner = self.state.lock().await;
                if self.lifecycle.is_cancelled()
                    || !inner.session_is_current(bind_session_generation)
                    || !inner.session_active
                {
                    return Err(ShortcutError::SessionError {
                        reason: "Portal session closed before shortcut binding completed".into(),
                    });
                }
                inner.state = ShortcutState::Bound;
                inner.shortcut_count = bindings.len() as u32;
                inner.bindings = bindings.clone();
                info!(count = bindings.len(), "Portal shortcuts configured");
                Ok(bindings)
            }
            Err(error @ ShortcutError::UserCancelled) => {
                let mut inner = self.state.lock().await;
                if self.lifecycle.is_cancelled()
                    || !inner.session_is_current(bind_session_generation)
                    || !inner.session_active
                {
                    return Err(ShortcutError::SessionError {
                        reason: "Portal session closed before shortcut binding completed".into(),
                    });
                }
                inner.state = ShortcutState::Denied;
                inner.last_error = Some(PortalDiagnosticError {
                    operation: "BindShortcuts".into(),
                    category: error.category().into(),
                    message: error.diagnostic_message(),
                });
                Err(error)
            }
            Err(error) => {
                self.record_error_for_session(
                    "BindShortcuts",
                    &error,
                    bind_session_generation,
                    true,
                )
                .await;
                Err(error)
            }
        }
    }

    /// 返回当前会话已注册的全部快捷键绑定（只读快照）。
    pub async fn bindings(&self) -> Vec<ShortcutBinding> {
        self.state.lock().await.bindings.clone()
    }

    /// 返回 toggle-search 快捷键当前实际注册的触发器；未注册返回 `None`。
    pub async fn toggle_search_trigger(&self) -> Option<String> {
        let inner = self.state.lock().await;
        inner
            .bindings
            .iter()
            .find(|binding| binding.id == toggle_search_shortcut_id())
            .and_then(|binding| {
                binding
                    .actual_trigger
                    .clone()
                    .or_else(|| Some(binding.preferred_trigger.clone()))
            })
            .filter(|trigger| !trigger.is_empty())
    }

    /// 关闭当前 Portal 会话以注销本进程注册的全部全局快捷键，但保持适配器可用：
    /// 之后的 `bind_all` 会重新开会话。
    ///
    /// 先清会话身份再关会话，确保 `close_session()` 触发的 `SessionClosed`
    /// 不会被当成掉线而安排自动恢复。
    pub async fn release_session(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        if self.lifecycle.is_cancelled() {
            return Err(shutdown_error());
        }
        self.invalidate_pending_recovery_locked().await;
        let snapshot = {
            let mut inner = self.state.lock().await;
            if inner.shutting_down {
                return Err(shutdown_error());
            }
            inner.session_generation = inner.session_generation.wrapping_add(1);
            inner.session_active = false;
            inner.active_portal_session_id = None;
            inner.bind_attempted_in_current_session = false;
            inner.shortcut_count = 0;
            inner.bindings.clear();
            inner.state = ShortcutState::Unconfigured;
            inner.snapshot()
        };
        self.client.close_session().await;
        Ok(snapshot)
    }

    /// 显式打开一个新的 Portal 会话并列出当前绑定。
    /// 此方法有意绝不调用 `bind_toggle_search`。
    pub async fn reconnect(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        self.ensure_running().await?;
        self.invalidate_pending_recovery_locked().await;
        self.ensure_event_consumer_locked().await?;
        self.open_session_and_list().await
    }

    /// 返回当前面向操作员的诊断快照。
    pub async fn diagnostics(&self) -> ShortcutSnapshot {
        self.state.lock().await.snapshot()
    }

    /// 停止本地事件/恢复任务并关闭平台会话。
    ///
    /// 在等待 `operation_lock` *之前*，会先宣布关闭并发出取消信号：当前持有该锁的
    /// Portal 调用必须能够经由其取消分支退出。任务创建和句柄注册仍由
    /// `operation_lock` 串行化，因此在取消之后，本方法可以安全地收集所有已注册的任务。
    pub async fn shutdown(&self) {
        let should_close = {
            let mut inner = self.state.lock().await;
            if inner.shutting_down {
                false
            } else {
                inner.shutting_down = true;
                inner.session_active = false;
                inner.active_portal_session_id = None;
                inner.state = ShortcutState::Unavailable {
                    reason: "Portal shortcut adapter is shut down".into(),
                };
                inner.recovery_scheduled = false;
                inner.session_generation = inner.session_generation.wrapping_add(1);
                inner.recovery_generation = inner.recovery_generation.wrapping_add(1);
                true
            }
        };
        if !should_close {
            return;
        }

        self.lifecycle.cancel();

        // 生命周期任务的创建和句柄的注册发生在正常操作持有此锁期间。上面的取消操作
        // 保证当前被阻塞的 Portal 调用会迅速让出该锁，而不是让关闭操作永远等待
        // 外部 Portal I/O。
        let _operation = self.operation_lock.lock().await;
        let (event_task, recovery_task) = {
            let mut inner = self.state.lock().await;
            (inner.event_task.take(), inner.recovery_task.take())
        };

        abort_and_join(event_task).await;
        abort_and_join(recovery_task).await;
        self.client.close_session().await;
    }

}

/// 门面 trait 实现：只委托给上面的固有方法，状态机逻辑不重复。
#[async_trait::async_trait]
impl crate::shortcut::ShortcutService for ShortcutAdapter {
    async fn state(&self) -> ShortcutState {
        ShortcutAdapter::state(self).await
    }
    async fn initialize(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        ShortcutAdapter::initialize(self).await
    }
    async fn configure_search_shortcut(
        &self,
        preferred_trigger: &str,
    ) -> Result<ShortcutBinding, ShortcutError> {
        ShortcutAdapter::configure_search_shortcut(self, preferred_trigger).await
    }
    async fn bind_all(
        &self,
        specs: Vec<ShortcutBinding>,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        ShortcutAdapter::bind_all(self, specs).await
    }
    async fn bindings(&self) -> Vec<ShortcutBinding> {
        ShortcutAdapter::bindings(self).await
    }
    async fn toggle_search_trigger(&self) -> Option<String> {
        ShortcutAdapter::toggle_search_trigger(self).await
    }
    async fn release_session(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        ShortcutAdapter::release_session(self).await
    }
    async fn reconnect(&self) -> Result<ShortcutSnapshot, ShortcutError> {
        ShortcutAdapter::reconnect(self).await
    }
    async fn diagnostics(&self) -> ShortcutSnapshot {
        ShortcutAdapter::diagnostics(self).await
    }
    async fn shutdown(&self) {
        ShortcutAdapter::shutdown(self).await
    }
}
