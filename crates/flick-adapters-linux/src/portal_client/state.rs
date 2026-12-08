//! `AshpdPortalClient` 内部会话状态与关闭辅助。

use ashpd::desktop::{Session, global_shortcuts::GlobalShortcuts};
use std::sync::{
    Arc,
    atomic::AtomicBool,
};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use flick_platform::shortcut::client::ShortcutSessionId;

pub(super) type ActivatedStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = ashpd::desktop::global_shortcuts::Activated> + Send>>;
pub(super) type ClosedStream = std::pin::Pin<Box<dyn futures_util::Stream<Item = zbus::Message> + Send>>;

pub(super) struct AshpdPortalState {
    /// 已在远端创建但仍在准备其监听器流和 ListShortcuts 响应的会话。
    /// 将其保持在客户端所有，可在其变为活跃之前实现可安全取消的关闭。
    pub(super) pending: Option<PendingSession>,
    pub(super) active: Option<ActiveSession>,
    pub(super) next_session_id: u64,
}

pub(super) struct PendingSession {
    pub(super) session: Arc<Session<GlobalShortcuts>>,
}

pub(super) struct ActiveSession {
    pub(super) id: ShortcutSessionId,
    /// 持有针对此会话进行的所有调用所使用的 global-shortcuts 代理。
    pub(super) portal: Arc<GlobalShortcuts>,
    /// 持有 ashpd 会话对象，直到它被替换或关闭。
    pub(super) session: Arc<Session<GlobalShortcuts>>,
    pub(super) session_handle: String,
    pub(super) listener_cancel: CancellationToken,
    pub(super) listener_tasks: Vec<JoinHandle<()>>,
    /// 监听器流会立即被订阅，但其规范化事件会一直保留在这里，
    /// 直到适配器将此 id 发布为活跃状态。
    pub(super) events_activated: bool,
    pub(super) pending_events: Vec<flick_platform::shortcut::client::ShortcutEvent>,
}

#[derive(Clone)]
pub(super) struct ListenerContext {
    pub(super) state: Arc<tokio::sync::Mutex<AshpdPortalState>>,
    pub(super) event_tx: mpsc::UnboundedSender<flick_platform::shortcut::client::ShortcutEvent>,
    pub(super) session_id: ShortcutSessionId,
    pub(super) session_handle: String,
    pub(super) cancellation: CancellationToken,
    pub(super) transport_sent: Arc<AtomicBool>,
}

pub(super) async fn abort_and_join_all(tasks: Vec<JoinHandle<()>>) {
    for task in tasks {
        task.abort();
        let _ = task.await;
    }
}

pub(super) async fn close_active_session(mut active: ActiveSession) {
    active.listener_cancel.cancel();
    abort_and_join_all(std::mem::take(&mut active.listener_tasks)).await;
    if active.session.close().await.is_err() {
        debug!(
            operation = "CloseSession",
            error_category = "session",
            "Portal session close failed"
        );
    }
}

pub(super) async fn close_pending_session(pending: PendingSession) {
    close_unregistered_session(pending.session.as_ref()).await;
}

pub(super) async fn close_unregistered_session(session: &Session<GlobalShortcuts>) {
    if session.close().await.is_err() {
        debug!(
            operation = "CloseSession",
            error_category = "session",
            "Portal session close failed"
        );
    }
}
