//! Portal GlobalShortcuts 生命周期策略。
//!
//! 本模块负责状态转换、取消和恢复策略。[`PortalClient`] 负责持有特定于平台的
//! Portal/D-Bus 对象，并且只向本适配器报告规范化后的绑定、错误和事件。

use crate::portal_client::{PortalClient, PortalEvent, PortalSessionId};
use crate::session::{ShortcutBinding, ShortcutError, toggle_search_shortcut_id};
use crate::shortcut_state::{
    PortalDiagnosticError, PortalSnapshot, RecoveryBackoff, ShortcutState,
};
use flick_domain::UiIntent;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex as StdMutex},
};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// 用于转发 UI 意图（显示/隐藏搜索面板）的 trait。
pub trait IntentSink: Send + Sync {
    fn send_intent(&self, intent: UiIntent);

    /// 快捷键被激活。
    ///
    /// 默认行为保持 Phase 0 语义：只有 `show-search` 会切换搜索面板，
    /// 其它 id 一律忽略。宿主可覆盖此方法以分派用户自定义绑定。
    fn activate_shortcut(&self, shortcut_id: &str) {
        if shortcut_id == toggle_search_shortcut_id() {
            // 快捷键是切换语义：可见则收起、不可见则唤起。
            self.send_intent(UiIntent::ToggleSearchPanel);
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessedPortalEventKind {
    Activated,
    SessionClosed,
    TransportError,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessedPortalEvent {
    session_id: PortalSessionId,
    kind: ProcessedPortalEventKind,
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

/// Portal GlobalShortcuts 适配器。
///
/// 它强制实施 Phase 0 的不变量：每个 Portal 会话最多尝试一次绑定；只有显式的
/// 配置命令才能执行绑定；自动恢复仅创建会话并列出快捷键。
#[derive(Clone)]
pub struct PortalShortcutAdapter {
    state: Arc<Mutex<PortalInner>>,
    /// 串行化生命周期操作的启动、恢复任务的注册以及关闭。状态互斥锁绝不会在
    /// 等待 Portal 客户端期间被持有。
    operation_lock: Arc<Mutex<()>>,
    lifecycle: CancellationToken,
    intent_sink: Arc<dyn IntentSink>,
    client: Arc<dyn PortalClient>,
}

struct PortalInner {
    state: ShortcutState,
    session_active: bool,
    shortcut_count: u32,
    last_error: Option<PortalDiagnosticError>,
    reconnect_attempt: Option<u32>,
    backoff: RecoveryBackoff,
    bind_attempted_in_current_session: bool,
    /// 当前会话已注册的快捷键绑定快照，供宿主读取系统真实值。
    bindings: Vec<ShortcutBinding>,
    /// 可能影响当前状态的会话的稳定宿主标识。
    active_portal_session_id: Option<PortalSessionId>,
    /// 每当会话被打开或失效时都会变化。绑定完成操作必须与此代次匹配，
    /// 才能发布 `Bound` 状态。
    session_generation: u64,
    /// 每当安排恢复、手动失效或关闭时都会变化。延迟任务必须先与它匹配，
    /// 才能打开会话。
    recovery_generation: u64,
    event_consumer_started: bool,
    recovery_scheduled: bool,
    shutting_down: bool,
    event_task: Option<JoinHandle<()>>,
    recovery_task: Option<JoinHandle<()>>,
    #[cfg(test)]
    processed_event_observer: Option<mpsc::UnboundedSender<ProcessedPortalEvent>>,
}

impl PortalInner {
    fn snapshot(&self) -> PortalSnapshot {
        PortalSnapshot {
            state: self.state.clone(),
            session_active: self.session_active,
            shortcut_count: self.shortcut_count,
            last_error: self.last_error.clone(),
            reconnect_attempt: self.reconnect_attempt,
        }
    }

    fn session_is_current(&self, generation: u64) -> bool {
        !self.shutting_down && self.session_generation == generation
    }

    fn recovery_is_current(&self, generation: u64) -> bool {
        !self.shutting_down && self.recovery_scheduled && self.recovery_generation == generation
    }
}

impl PortalShortcutAdapter {
    /// 使用一个故意不可用的占位客户端构造适配器。
    ///
    /// Task 7 会将真正的 [`crate::portal_client::AshpdPortalClient`] 接入守护进程；
    /// 此构造函数绝不模拟成功的绑定。
    pub fn new(intent_sink: Arc<dyn IntentSink>) -> Self {
        Self::new_with_client(intent_sink, Arc::new(UnavailablePortalClient::new()))
    }

    /// 使用注入的平台客户端构造适配器。
    pub fn new_with_client(
        intent_sink: Arc<dyn IntentSink>,
        client: Arc<dyn PortalClient>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(PortalInner {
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
    async fn observe_processed_portal_events(
        &self,
    ) -> mpsc::UnboundedReceiver<ProcessedPortalEvent> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.state.lock().await.processed_event_observer = Some(sender);
        receiver
    }

    /// 启动一个 Portal 事件消费者，创建会话并列出绑定。
    /// 它绝不打开授权 UI，也不尝试执行绑定。
    pub async fn initialize(&self) -> Result<PortalSnapshot, ShortcutError> {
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
            description: crate::session::toggle_search_shortcut_description().to_string(),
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
    pub async fn release_session(&self) -> Result<PortalSnapshot, ShortcutError> {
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
    pub async fn reconnect(&self) -> Result<PortalSnapshot, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        self.ensure_running().await?;
        self.invalidate_pending_recovery_locked().await;
        self.ensure_event_consumer_locked().await?;
        self.open_session_and_list().await
    }

    /// 返回当前面向操作员的诊断快照。
    pub async fn diagnostics(&self) -> PortalSnapshot {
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

    async fn ensure_running(&self) -> Result<(), ShortcutError> {
        if self.lifecycle.is_cancelled() || self.state.lock().await.shutting_down {
            return Err(shutdown_error());
        }
        Ok(())
    }

    /// 仅在持有 `operation_lock` 时调用。
    async fn invalidate_pending_recovery_locked(&self) {
        let task = {
            let mut inner = self.state.lock().await;
            inner.recovery_generation = inner.recovery_generation.wrapping_add(1);
            inner.recovery_scheduled = false;
            inner.recovery_task.take()
        };
        abort_and_join(task).await;
    }

    /// 仅在持有 `operation_lock` 时调用。
    async fn ensure_event_consumer_locked(&self) -> Result<(), ShortcutError> {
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

    async fn open_session_and_list(&self) -> Result<PortalSnapshot, ShortcutError> {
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

    async fn bind_session_is_current(&self, generation: u64) -> bool {
        let inner = self.state.lock().await;
        !self.lifecycle.is_cancelled()
            && inner.session_is_current(generation)
            && inner.session_active
    }

    async fn handle_portal_event(&self, event: PortalEvent) {
        self.handle_portal_event_inner(event, false).await;
    }

    /// 处理客户端激活握手返回的事件，此时调用方已持有 `operation_lock`。
    /// 恢复调度不得再次尝试获取该不可重入的锁。
    async fn handle_portal_event_while_operation_locked(&self, event: PortalEvent) {
        self.handle_portal_event_inner(event, true).await;
    }

    async fn handle_portal_event_inner(&self, event: PortalEvent, operation_lock_held: bool) {
        #[cfg(test)]
        let processed_event = ProcessedPortalEvent::from(&event);

        match event {
            PortalEvent::Activated {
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
            PortalEvent::SessionClosed { session_id } => {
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
            PortalEvent::TransportError {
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
    async fn notify_portal_event_processed(&self, event: ProcessedPortalEvent) {
        let observer = self.state.lock().await.processed_event_observer.clone();
        if let Some(observer) = observer {
            let _ = observer.send(event);
        }
    }

    async fn event_matches_active_session(&self, session_id: PortalSessionId) -> bool {
        let inner = self.state.lock().await;
        !self.lifecycle.is_cancelled()
            && !inner.shutting_down
            && inner.session_active
            && inner.active_portal_session_id == Some(session_id)
    }

    /// 立即使当前会话失效，然后注册一个延迟恢复。正是这个失效操作阻止了
    /// 进行中的绑定稍后发布 `Bound`。
    async fn begin_recovery_for_session(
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
    async fn begin_recovery_for_session_while_operation_locked(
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

    async fn recovery_is_current(&self, generation: u64) -> bool {
        !self.lifecycle.is_cancelled() && self.state.lock().await.recovery_is_current(generation)
    }

    async fn finish_recovery(&self, generation: u64) {
        let mut inner = self.state.lock().await;
        if inner.recovery_is_current(generation) {
            inner.recovery_scheduled = false;
            inner.recovery_task = None;
        }
    }

    async fn record_error_for_session(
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

async fn abort_and_join(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
}

fn shutdown_error() -> ShortcutError {
    ShortcutError::SessionError {
        reason: "Portal shortcut adapter is shutting down".into(),
    }
}

/// 故意不工作的客户端，由 [`PortalShortcutAdapter::new`] 使用，
/// 直到 Task 7 将 [`crate::portal_client::AshpdPortalClient`] 接入守护进程。
struct UnavailablePortalClient {
    receiver: StdMutex<Option<mpsc::UnboundedReceiver<PortalEvent>>>,
}

impl UnavailablePortalClient {
    fn new() -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portal_client::PortalSession;
    use crate::session::toggle_search_shortcut_description;
    use async_trait::async_trait;
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;

    struct TestIntentSink {
        intents: StdMutex<Vec<UiIntent>>,
        activated: StdMutex<Vec<String>>,
    }

    impl TestIntentSink {
        fn new() -> Self {
            Self {
                intents: StdMutex::new(Vec::new()),
                activated: StdMutex::new(Vec::new()),
            }
        }

        fn intents(&self) -> Vec<UiIntent> {
            self.intents.lock().unwrap().clone()
        }

        fn activated(&self) -> Vec<String> {
            self.activated.lock().unwrap().clone()
        }
    }

    impl IntentSink for TestIntentSink {
        fn send_intent(&self, intent: UiIntent) {
            self.intents.lock().unwrap().push(intent);
        }

        fn activate_shortcut(&self, shortcut_id: &str) {
            self.activated.lock().unwrap().push(shortcut_id.to_string());
            if shortcut_id == toggle_search_shortcut_id() {
                self.send_intent(UiIntent::ToggleSearchPanel);
            }
        }
    }

    struct TestPortalClient {
        sessions: StdMutex<VecDeque<PortalSession>>,
        open_and_list_calls: StdMutex<u32>,
        bind_calls: StdMutex<u32>,
        activated_session_ids: StdMutex<Vec<PortalSessionId>>,
        buffered_before_activation: StdMutex<VecDeque<PortalEvent>>,
        event_sender: mpsc::UnboundedSender<PortalEvent>,
        event_receiver: StdMutex<Option<mpsc::UnboundedReceiver<PortalEvent>>>,
    }

    impl TestPortalClient {
        fn new(sessions: impl IntoIterator<Item = PortalSession>) -> Self {
            let (event_sender, event_receiver) = mpsc::unbounded_channel();
            Self {
                sessions: StdMutex::new(sessions.into_iter().collect()),
                open_and_list_calls: StdMutex::new(0),
                bind_calls: StdMutex::new(0),
                activated_session_ids: StdMutex::new(Vec::new()),
                buffered_before_activation: StdMutex::new(VecDeque::new()),
                event_sender,
                event_receiver: StdMutex::new(Some(event_receiver)),
            }
        }

        fn emit(&self, event: PortalEvent) {
            self.event_sender.send(event).unwrap();
        }

        fn open_and_list_calls(&self) -> u32 {
            *self.open_and_list_calls.lock().unwrap()
        }

        fn bind_calls(&self) -> u32 {
            *self.bind_calls.lock().unwrap()
        }

        fn activated_session_ids(&self) -> Vec<PortalSessionId> {
            self.activated_session_ids.lock().unwrap().clone()
        }

        /// 模拟这样一个 Portal 信号：订阅的监听器在 Flick 确认发布返回的宿主
        /// 会话 id 之前就观察到了它。
        fn buffer_before_activation(&self, event: PortalEvent) {
            self.buffered_before_activation
                .lock()
                .unwrap()
                .push_back(event);
        }
    }

    #[async_trait]
    impl PortalClient for TestPortalClient {
        async fn open_session_and_list(&self) -> Result<PortalSession, ShortcutError> {
            *self.open_and_list_calls.lock().unwrap() += 1;
            self.sessions
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ShortcutError::SessionError {
                    reason: "test session queue exhausted".into(),
                })
        }

        async fn activate_session_events(
            &self,
            session_id: PortalSessionId,
        ) -> Result<Vec<PortalEvent>, ShortcutError> {
            self.activated_session_ids.lock().unwrap().push(session_id);
            Ok(self
                .buffered_before_activation
                .lock()
                .unwrap()
                .drain(..)
                .collect())
        }

        async fn bind_toggle_search(
            &self,
            _preferred_trigger: &str,
        ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
            *self.bind_calls.lock().unwrap() += 1;
            Ok(Vec::new())
        }

        async fn bind_shortcuts(
            &self,
            specs: &[ShortcutBinding],
        ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
            *self.bind_calls.lock().unwrap() += 1;
            Ok(specs
                .iter()
                .map(|spec| ShortcutBinding {
                    actual_trigger: Some(spec.preferred_trigger.clone()),
                    ..spec.clone()
                })
                .collect())
        }

        async fn close_session(&self) {}

        fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<PortalEvent>> {
            self.event_receiver.lock().unwrap().take()
        }
    }

    fn show_search_binding(trigger: &str) -> ShortcutBinding {
        ShortcutBinding {
            id: toggle_search_shortcut_id().into(),
            description: toggle_search_shortcut_description().into(),
            preferred_trigger: trigger.into(),
            actual_trigger: Some(trigger.into()),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn buffered_b_close_before_event_activation_cannot_publish_bound() {
        let session_a = PortalSessionId::new(51);
        let session_b = PortalSessionId::new(52);
        let client = Arc::new(TestPortalClient::new([
            PortalSession {
                id: session_a,
                bindings: Vec::new(),
            },
            PortalSession {
                id: session_b,
                bindings: vec![show_search_binding("Ctrl+Space")],
            },
        ]));
        let intent_sink = Arc::new(TestIntentSink::new());
        let adapter = PortalShortcutAdapter::new_with_client(intent_sink.clone(), client.clone());

        adapter.initialize().await.unwrap();
        // 这个假客户端已经订阅了 B，但会对此信号保密，
        // 直到适配器发布 B 并显式激活转发为止。
        client.buffer_before_activation(PortalEvent::SessionClosed {
            session_id: session_b,
        });

        let reconnect =
            tokio::time::timeout(std::time::Duration::from_secs(1), adapter.reconnect())
                .await
                .expect("event activation handshake did not complete");
        assert!(matches!(reconnect, Err(ShortcutError::SessionError { .. })));

        let snapshot = adapter.diagnostics().await;
        assert_eq!(snapshot.state, ShortcutState::Recovering { attempt: 0 });
        assert!(!snapshot.session_active);
        assert_eq!(client.open_and_list_calls(), 2);
        assert_eq!(client.bind_calls(), 0);
        assert_eq!(client.activated_session_ids(), vec![session_a, session_b]);
        assert!(intent_sink.intents().is_empty());
    }

    #[tokio::test]
    async fn stale_session_events_after_b_reconnect_cannot_schedule_recovery() {
        let session_a = PortalSessionId::new(41);
        let session_b = PortalSessionId::new(42);
        let client = Arc::new(TestPortalClient::new([
            PortalSession {
                id: session_a,
                bindings: Vec::new(),
            },
            PortalSession {
                id: session_b,
                bindings: vec![show_search_binding("Ctrl+Space")],
            },
        ]));
        let intent_sink = Arc::new(TestIntentSink::new());
        let adapter = PortalShortcutAdapter::new_with_client(intent_sink.clone(), client.clone());

        adapter.initialize().await.unwrap();
        let snapshot = adapter.reconnect().await.unwrap();
        assert_eq!(snapshot.state, ShortcutState::Bound);

        let mut processed_events = adapter.observe_processed_portal_events().await;
        client.emit(PortalEvent::SessionClosed {
            session_id: session_a,
        });
        client.emit(PortalEvent::TransportError {
            session_id: session_a,
            message: "old session listener ended".into(),
        });
        client.emit(PortalEvent::Activated {
            session_id: session_a,
            shortcut_id: toggle_search_shortcut_id().into(),
            activation_token: None,
        });
        client.emit(PortalEvent::Activated {
            session_id: session_b,
            shortcut_id: toggle_search_shortcut_id().into(),
            activation_token: None,
        });

        let target = ProcessedPortalEvent {
            session_id: session_b,
            kind: ProcessedPortalEventKind::Activated,
        };
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while let Some(event) = processed_events.recv().await {
                if event == target {
                    return;
                }
            }
            panic!("Portal event receiver closed before B activation was processed");
        })
        .await
        .expect("B activation was not processed");
    }

    #[tokio::test]
    async fn bind_all_registers_multiple_shortcuts() {
        let session_id = PortalSessionId::new(61);
        let client = Arc::new(TestPortalClient::new([PortalSession {
            id: session_id,
            bindings: Vec::new(),
        }]));
        let sink = Arc::new(TestIntentSink::new());
        let adapter = PortalShortcutAdapter::new_with_client(sink, client.clone());
        adapter.initialize().await.unwrap();

        let specs = vec![
            show_search_binding("Ctrl+Space"),
            ShortcutBinding {
                id: "dev-env".into(),
                description: "启动开发环境".into(),
                preferred_trigger: "Ctrl+Alt+D".into(),
                actual_trigger: None,
            },
        ];
        let bound = adapter.bind_all(specs).await.unwrap();
        assert_eq!(bound.len(), 2);
        assert_eq!(client.bind_calls(), 1);
        let snapshot = adapter.diagnostics().await;
        assert_eq!(snapshot.state, ShortcutState::Bound);
        assert_eq!(snapshot.shortcut_count, 2);
    }

    #[tokio::test]
    async fn custom_shortcut_activation_is_forwarded_to_sink() {
        let session_id = PortalSessionId::new(62);
        let client = Arc::new(TestPortalClient::new([PortalSession {
            id: session_id,
            bindings: vec![show_search_binding("Ctrl+Space")],
        }]));
        let sink = Arc::new(TestIntentSink::new());
        let adapter = PortalShortcutAdapter::new_with_client(sink.clone(), client.clone());
        adapter.initialize().await.unwrap();

        client.emit(PortalEvent::Activated {
            session_id,
            shortcut_id: "dev-env".into(),
            activation_token: None,
        });

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if !sink.activated().is_empty() {
                    break;
                }
                sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("custom activation was not forwarded");
        assert_eq!(sink.activated(), vec!["dev-env".to_string()]);
        assert!(sink.intents().is_empty());
    }
}
