//! 由 ashpd 支撑的真正 xdg-desktop-portal GlobalShortcuts 客户端。

use ashpd::desktop::{
    Session,
    global_shortcuts::{GlobalShortcuts, NewShortcut},
};
use flick_platform::shortcut::{
    ShortcutBinding, ShortcutError, toggle_search_shortcut_description, toggle_search_shortcut_id,
};
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Mutex, mpsc};

use super::mapping::{
    bind_error, session_error, session_handle, shortcut_bindings, unavailable_error,
    validate_bind_response,
};
use super::state::{
    ActivatedStream, ActiveSession, ClosedStream, ListenerContext, PendingSession,
    abort_and_join_all, close_active_session, close_pending_session, close_unregistered_session,
};
use flick_platform::shortcut::client::{
    ShortcutClient, ShortcutEvent, ShortcutSession, ShortcutSessionId,
};

/// 由 ashpd 支撑的真正 xdg-desktop-portal GlobalShortcuts 客户端。
///
/// ashpd 和 zbus 的值被刻意限制在此实现内部；
/// 调用方仅通过 [`ShortcutClient`] 的规范化类型进行交互。
pub struct AshpdPortalClient {
    state: Arc<Mutex<super::state::AshpdPortalState>>,
    /// 串行化完整的公开 Portal 操作。特别是，替换会话不会与绑定或关闭操作产生竞态。
    operation_lock: Mutex<()>,
    event_tx: mpsc::UnboundedSender<ShortcutEvent>,
    event_rx: StdMutex<Option<mpsc::UnboundedReceiver<ShortcutEvent>>>,
    /// 进程级只做一次 host-app 注册（写出 `.desktop` 并 `Register`）。
    app_id_registered: AtomicBool,
    /// 供 portal 注册与会话共享的**专用** D-Bus 连接。
    ///
    /// 不复用 ashpd 的进程级全局连接：gpui 等组件可能先经 ashpd 触碰全局连接，
    /// 使其被 portal 以「空 app id」关联，从而让 `CreateSession` 报
    /// "An app id is required"。专用连接可确保「注册」与「CreateSession」一致。
    connection: StdMutex<Option<zbus::Connection>>,
}

impl AshpdPortalClient {
    /// 创建一个带有一个规范化事件接收端的 Portal 客户端。
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            state: Arc::new(Mutex::new(super::state::AshpdPortalState {
                pending: None,
                active: None,
                next_session_id: 1,
            })),
            operation_lock: Mutex::new(()),
            event_tx,
            event_rx: StdMutex::new(Some(event_rx)),
            app_id_registered: AtomicBool::new(false),
            connection: StdMutex::new(None),
        }
    }

    /// 取得（必要时创建）本客户端专用的 session-bus 连接。
    async fn connection(&self) -> Result<zbus::Connection, ShortcutError> {
        if let Some(existing) = self
            .connection
            .lock()
            .expect("portal connection slot poisoned")
            .clone()
        {
            return Ok(existing);
        }
        let connection =
            zbus::Connection::session()
                .await
                .map_err(|error| ShortcutError::Unavailable {
                    reason: format!("Failed to connect to the session bus:{error}"),
                })?;
        let mut slot = self
            .connection
            .lock()
            .expect("portal connection slot poisoned");
        Ok(slot.get_or_insert(connection).clone())
    }

    /// 首次使用时在专用连接上注册 host-app 身份。GNOME 下若缺少这一步，
    /// `CreateSession` 会直接以 "An app id is required" 失败。
    async fn ensure_app_id_registered(&self, connection: zbus::Connection) {
        if self.app_id_registered.load(Ordering::SeqCst) {
            return;
        }
        match crate::portal_identity::register_portal_app_id_with_connection(connection).await {
            Ok(()) => {
                self.app_id_registered.store(true, Ordering::SeqCst);
                tracing::info!("portal host-app identity registered");
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "portal host-app 注册失败；GlobalShortcuts 可能不可用（需可解析的 .desktop，Exec 指向存在的二进制）"
                );
            }
        }
    }

    /// 在状态互斥锁之外关闭之前，取出客户端持有的所有远端会话。
    /// 在正常打开过程中，`pending` 和 `active` 是互斥的，但这里出于防御性
    /// 将两者都取出，以确保替换和关闭不会遗留远端会话。
    async fn take_registered_sessions(&self) -> (Option<PendingSession>, Option<ActiveSession>) {
        let mut state = self.state.lock().await;
        (state.pending.take(), state.active.take())
    }

    async fn close_registered_sessions(&self) {
        let (pending, active) = self.take_registered_sessions().await;
        if let Some(active) = active {
            close_active_session(active).await;
        }
        if let Some(pending) = pending {
            close_pending_session(pending).await;
        }
    }

    /// 在 CreateSession 成功后立即注册会话。在此之前不得进行任何信号订阅或
    /// 等待 ListShortcuts，因为如果打开 future 被取消，关闭操作必须能够
    /// 找到并关闭此句柄。
    async fn register_pending_session(
        &self,
        session: Arc<Session<GlobalShortcuts>>,
    ) -> Result<(), ShortcutError> {
        let mut state = self.state.lock().await;
        if state.pending.is_some() || state.active.is_some() {
            return Err(ShortcutError::SessionError {
                reason: "Portal session replacement was not serialized".into(),
            });
        }
        state.pending = Some(PendingSession { session });
        Ok(())
    }

    /// 仅当待处理会话正是正在准备的那一个时才取出它。
    /// 这使得失败清理具有幂等性：在关闭/替换已将其取走之后，本方法返回 `None`，
    /// 而不是发出第二次 Close。
    async fn take_matching_pending_session(
        &self,
        session: &Arc<Session<GlobalShortcuts>>,
    ) -> Option<PendingSession> {
        let mut state = self.state.lock().await;
        if state
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.session, session))
        {
            state.pending.take()
        } else {
            None
        }
    }

    async fn close_matching_pending_session(
        &self,
        session: &Arc<Session<GlobalShortcuts>>,
    ) -> bool {
        let Some(pending) = self.take_matching_pending_session(session).await else {
            return false;
        };
        close_pending_session(pending).await;
        true
    }

    /// 将已注册的待处理会话转换为活跃的监听器所有权。
    /// 流已由调用方订阅；在适配器通过 `activate_session_events` 确认发布之前，
    /// 转发仍处于门控状态。
    async fn install_listeners(
        &self,
        portal: GlobalShortcuts,
        session: Arc<Session<GlobalShortcuts>>,
        session_handle: String,
        activated_stream: ActivatedStream,
        closed_stream: ClosedStream,
    ) -> Result<ShortcutSessionId, ShortcutError> {
        let listener_cancel = tokio_util::sync::CancellationToken::new();
        let session_id = {
            let mut state = self.state.lock().await;
            if state.active.is_some() {
                None
            } else if let Some(pending) = state.pending.take() {
                if !Arc::ptr_eq(&pending.session, &session) {
                    state.pending = Some(pending);
                    None
                } else {
                    let session_id = ShortcutSessionId::new(state.next_session_id);
                    state.next_session_id = state.next_session_id.wrapping_add(1);
                    state.active = Some(ActiveSession {
                        id: session_id,
                        portal: Arc::new(portal),
                        session: pending.session,
                        session_handle: session_handle.clone(),
                        listener_cancel: listener_cancel.clone(),
                        listener_tasks: Vec::new(),
                        events_activated: false,
                        pending_events: Vec::new(),
                    });
                    Some(session_id)
                }
            } else {
                None
            }
        };

        let Some(session_id) = session_id else {
            if !self.close_matching_pending_session(&session).await {
                close_unregistered_session(session.as_ref()).await;
            }
            return Err(ShortcutError::SessionError {
                reason: "Portal session replacement was not serialized".into(),
            });
        };

        let listener = ListenerContext {
            state: self.state.clone(),
            event_tx: self.event_tx.clone(),
            session_id,
            session_handle,
            cancellation: listener_cancel.clone(),
            transport_sent: Arc::new(AtomicBool::new(false)),
        };
        let closed_sent = Arc::new(AtomicBool::new(false));
        let activated_task = tokio::spawn(super::listen::forward_activated(
            activated_stream,
            listener.clone(),
        ));
        let closed_task = tokio::spawn(super::listen::forward_closed(
            closed_stream,
            listener,
            closed_sent,
        ));
        let tasks = vec![activated_task, closed_task];

        let is_current = self
            .state
            .lock()
            .await
            .active
            .as_ref()
            .is_some_and(|active| active.id == session_id)
            && !listener_cancel.is_cancelled();
        if is_current {
            let mut state = self.state.lock().await;
            let active = state
                .active
                .as_mut()
                .expect("active session disappeared before listener registration");
            active.listener_tasks = tasks;
            return Ok(session_id);
        }

        listener_cancel.cancel();
        abort_and_join_all(tasks).await;
        let stale = {
            let mut state = self.state.lock().await;
            if state
                .active
                .as_ref()
                .is_some_and(|active| active.id == session_id)
            {
                state.active.take()
            } else {
                None
            }
        };
        if let Some(stale) = stale {
            close_active_session(stale).await;
        }
        Err(ShortcutError::SessionError {
            reason: "Portal session changed while installing listeners".into(),
        })
    }
}

impl Default for AshpdPortalClient {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl ShortcutClient for AshpdPortalClient {
    async fn open_session_and_list(&self) -> Result<ShortcutSession, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        self.close_registered_sessions().await;
        let connection = self.connection().await?;
        self.ensure_app_id_registered(connection.clone()).await;

        let portal = GlobalShortcuts::with_connection(connection)
            .await
            .map_err(|error| unavailable_error("GlobalShortcuts", error))?;
        let session = Arc::new(
            portal
                .create_session(Default::default())
                .await
                .map_err(|error| unavailable_error("CreateSession", error))?,
        );
        if let Err(error) = self.register_pending_session(session.clone()).await {
            close_unregistered_session(session.as_ref()).await;
            return Err(error);
        }

        let preparation = async {
            let session_handle = session_handle(session.as_ref())?;

            // 在生成任何监听器任务之前，以及在 ListShortcuts 使此会话对 Flick
            // 可见之前，两个信号都已完成注册。
            let activated_stream =
                session_error("ReceiveActivated", portal.receive_activated().await)?;
            let closed_stream =
                super::listen::session_closed_stream(&portal, &session_handle).await?;

            let request = session_error(
                "ListShortcuts",
                portal
                    .list_shortcuts(session.as_ref(), Default::default())
                    .await,
            )?;
            let response = session_error("ListShortcuts", request.response())?;
            Ok::<_, ShortcutError>((
                session_handle,
                Box::pin(activated_stream) as ActivatedStream,
                closed_stream,
                shortcut_bindings(response.shortcuts()),
            ))
        }
        .await;

        match preparation {
            Ok((session_handle, activated_stream, closed_stream, bindings)) => {
                let id = self
                    .install_listeners(
                        portal,
                        session,
                        session_handle,
                        activated_stream,
                        closed_stream,
                    )
                    .await?;
                Ok(ShortcutSession { id, bindings })
            }
            Err(error) => {
                if !self.close_matching_pending_session(&session).await {
                    close_unregistered_session(session.as_ref()).await;
                }
                Err(error)
            }
        }
    }

    async fn activate_session_events(
        &self,
        session_id: ShortcutSessionId,
    ) -> Result<Vec<ShortcutEvent>, ShortcutError> {
        let _operation = self.operation_lock.lock().await;
        let mut state = self.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return Err(ShortcutError::Unavailable {
                reason: "Portal shortcut session is not initialized".into(),
            });
        };
        if active.id != session_id {
            return Err(ShortcutError::SessionError {
                reason: "Portal shortcut session changed before event activation".into(),
            });
        }
        if active.events_activated {
            return Ok(Vec::new());
        }

        active.events_activated = true;
        Ok(std::mem::take(&mut active.pending_events))
    }

    async fn bind_toggle_search(
        &self,
        preferred_trigger: &str,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        let spec = ShortcutBinding {
            id: toggle_search_shortcut_id().to_string(),
            description: toggle_search_shortcut_description().to_string(),
            preferred_trigger: preferred_trigger.to_string(),
            actual_trigger: None,
        };
        self.bind_shortcuts(&[spec]).await
    }

    async fn bind_shortcuts(
        &self,
        specs: &[ShortcutBinding],
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let _operation = self.operation_lock.lock().await;
        let (portal, session) = {
            let state = self.state.lock().await;
            let Some(active) = state.active.as_ref() else {
                return Err(ShortcutError::Unavailable {
                    reason: "Portal shortcut session is not initialized".into(),
                });
            };
            (active.portal.clone(), active.session.clone())
        };

        let shortcuts: Vec<NewShortcut> = specs
            .iter()
            .map(|spec| {
                NewShortcut::new(spec.id.as_str(), spec.description.as_str())
                    .preferred_trigger(Some(spec.preferred_trigger.as_str()))
            })
            .collect();
        let request = portal
            .bind_shortcuts(session.as_ref(), &shortcuts, None, Default::default())
            .await
            .map_err(bind_error)?;
        let response = request.response().map_err(bind_error)?;
        validate_bind_response(shortcut_bindings(response.shortcuts()))
    }

    async fn close_session(&self) {
        let _operation = self.operation_lock.lock().await;
        self.close_registered_sessions().await;
    }

    fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<ShortcutEvent>> {
        self.event_rx.lock().unwrap().take()
    }
}
