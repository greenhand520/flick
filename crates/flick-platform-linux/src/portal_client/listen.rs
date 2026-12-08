//! 事件流转发与会话关闭信号监听。

use ashpd::desktop::global_shortcuts::GlobalShortcuts;
use futures_util::StreamExt;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::state::{ClosedStream, ListenerContext};
use flick_platform::shortcut::ShortcutError;
use flick_platform::shortcut::client::ShortcutEvent;

pub(super) async fn session_closed_stream(
    portal: &GlobalShortcuts,
    session_handle: &str,
) -> Result<ClosedStream, ShortcutError> {
    // ashpd 0.13.13 的 `Session::receive_closed` 会保守地捕获其接收端生命周期。
    // 这里使用相同的会话对象路径和 D-Bus 连接创建一个私有的监听器代理，
    // 同时保留 ashpd Session 作为绑定和关闭操作所使用的权威对象。
    let session_proxy = zbus::Proxy::new_owned(
        portal.connection().clone(),
        "org.freedesktop.portal.Desktop",
        session_handle.to_owned(),
        "org.freedesktop.portal.Session",
    )
    .await
    .map_err(|error| super::mapping::session_zbus_error("ReceiveClosed", error))?;
    let stream = session_proxy
        .receive_signal("Closed")
        .await
        .map_err(|error| super::mapping::session_zbus_error("ReceiveClosed", error))?;
    Ok(Box::pin(stream))
}

pub(super) async fn forward_activated(
    mut stream: super::state::ActivatedStream,
    listener: ListenerContext,
) {
    loop {
        tokio::select! {
            _ = listener.cancellation.cancelled() => return,
            event = stream.next() => match event {
                Some(event) => {
                    if event.session_handle().as_str() == listener.session_handle {
                        queue_or_forward_event(
                            &listener,
                            ShortcutEvent::Activated {
                                session_id: listener.session_id,
                                shortcut_id: event.shortcut_id().to_owned(),
                                // Portal 激活令牌有意不对外暴露。
                                activation_token: None,
                            },
                        ).await;
                    }
                }
                None => {
                    send_transport_once(&listener, "Activated listener ended").await;
                    return;
                }
            }
        }
    }
}

pub(super) async fn forward_closed(
    mut stream: ClosedStream,
    listener: ListenerContext,
    closed_sent: Arc<AtomicBool>,
) {
    tokio::select! {
        _ = listener.cancellation.cancelled() => {}
        event = stream.next() => match event {
            Some(_) => {
                if !closed_sent.swap(true, Ordering::AcqRel) {
                    queue_or_forward_event(
                        &listener,
                        ShortcutEvent::SessionClosed {
                            session_id: listener.session_id,
                        },
                    ).await;
                    listener.cancellation.cancel();
                }
            }
            None => {
                send_transport_once(&listener, "Closed listener ended").await;
            }
        }
    }
}

/// 在适配器尚未发布此会话期间追加事件。一旦收到宿主确认，实时事件便会流向适配器。
pub(super) async fn queue_or_forward_event(listener: &ListenerContext, event: ShortcutEvent) {
    if listener.cancellation.is_cancelled() {
        return;
    }

    let should_forward = {
        let mut state = listener.state.lock().await;
        let Some(active) = state.active.as_mut() else {
            return;
        };
        if active.id != listener.session_id || active.session_handle != listener.session_handle {
            return;
        }
        if active.events_activated {
            true
        } else {
            active.pending_events.push(event.clone());
            false
        }
    };

    if should_forward {
        let _ = listener.event_tx.send(event);
    }
}

async fn send_transport_once(listener: &ListenerContext, message: &str) {
    if !listener.cancellation.is_cancelled()
        && !listener.transport_sent.swap(true, Ordering::AcqRel)
    {
        queue_or_forward_event(
            listener,
            ShortcutEvent::TransportError {
                session_id: listener.session_id,
                message: message.into(),
            },
        )
        .await;
    }
}
