//! [`ShortcutAdapter`] 生命周期与事件路由单测。

use super::adapter::ShortcutAdapter;
use super::client::{ShortcutClient, ShortcutEvent, ShortcutSession, ShortcutSessionId};
use super::inner::{ProcessedShortcutEvent, ProcessedShortcutEventKind};
use super::intent::IntentSink;
use super::state::ShortcutState;
use super::{
    ShortcutBinding, ShortcutError, toggle_search_shortcut_description, toggle_search_shortcut_id,
};
use async_trait::async_trait;
use flick_domain::UiIntent;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex as StdMutex},
};
use tokio::sync::mpsc;
use tokio::time::sleep;

#[cfg(test)]
mod adapter_tests {
    use super::*;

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

    struct TestShortcutClient {
        sessions: StdMutex<VecDeque<ShortcutSession>>,
        open_and_list_calls: StdMutex<u32>,
        bind_calls: StdMutex<u32>,
        activated_session_ids: StdMutex<Vec<ShortcutSessionId>>,
        buffered_before_activation: StdMutex<VecDeque<ShortcutEvent>>,
        event_sender: mpsc::UnboundedSender<ShortcutEvent>,
        event_receiver: StdMutex<Option<mpsc::UnboundedReceiver<ShortcutEvent>>>,
    }

    impl TestShortcutClient {
        fn new(sessions: impl IntoIterator<Item = ShortcutSession>) -> Self {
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

        fn emit(&self, event: ShortcutEvent) {
            self.event_sender.send(event).unwrap();
        }

        fn open_and_list_calls(&self) -> u32 {
            *self.open_and_list_calls.lock().unwrap()
        }

        fn bind_calls(&self) -> u32 {
            *self.bind_calls.lock().unwrap()
        }

        fn activated_session_ids(&self) -> Vec<ShortcutSessionId> {
            self.activated_session_ids.lock().unwrap().clone()
        }

        /// 模拟这样一个 Portal 信号：订阅的监听器在 Flick 确认发布返回的宿主
        /// 会话 id 之前就观察到了它。
        fn buffer_before_activation(&self, event: ShortcutEvent) {
            self.buffered_before_activation
                .lock()
                .unwrap()
                .push_back(event);
        }
    }

    #[async_trait]
    impl ShortcutClient for TestShortcutClient {
        async fn open_session_and_list(&self) -> Result<ShortcutSession, ShortcutError> {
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
            session_id: ShortcutSessionId,
        ) -> Result<Vec<ShortcutEvent>, ShortcutError> {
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

        fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<ShortcutEvent>> {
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
        let session_a = ShortcutSessionId::new(51);
        let session_b = ShortcutSessionId::new(52);
        let client = Arc::new(TestShortcutClient::new([
            ShortcutSession {
                id: session_a,
                bindings: Vec::new(),
            },
            ShortcutSession {
                id: session_b,
                bindings: vec![show_search_binding("Ctrl+Space")],
            },
        ]));
        let intent_sink = Arc::new(TestIntentSink::new());
        let adapter = ShortcutAdapter::new_with_client(intent_sink.clone(), client.clone());

        adapter.initialize().await.unwrap();
        // 这个假客户端已经订阅了 B，但会对此信号保密，
        // 直到适配器发布 B 并显式激活转发为止。
        client.buffer_before_activation(ShortcutEvent::SessionClosed {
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
        let session_a = ShortcutSessionId::new(41);
        let session_b = ShortcutSessionId::new(42);
        let client = Arc::new(TestShortcutClient::new([
            ShortcutSession {
                id: session_a,
                bindings: Vec::new(),
            },
            ShortcutSession {
                id: session_b,
                bindings: vec![show_search_binding("Ctrl+Space")],
            },
        ]));
        let intent_sink = Arc::new(TestIntentSink::new());
        let adapter = ShortcutAdapter::new_with_client(intent_sink.clone(), client.clone());

        adapter.initialize().await.unwrap();
        let snapshot = adapter.reconnect().await.unwrap();
        assert_eq!(snapshot.state, ShortcutState::Bound);

        let mut processed_events = adapter.observe_processed_portal_events().await;
        client.emit(ShortcutEvent::SessionClosed {
            session_id: session_a,
        });
        client.emit(ShortcutEvent::TransportError {
            session_id: session_a,
            message: "old session listener ended".into(),
        });
        client.emit(ShortcutEvent::Activated {
            session_id: session_a,
            shortcut_id: toggle_search_shortcut_id().into(),
            activation_token: None,
        });
        client.emit(ShortcutEvent::Activated {
            session_id: session_b,
            shortcut_id: toggle_search_shortcut_id().into(),
            activation_token: None,
        });

        let target = ProcessedShortcutEvent {
            session_id: session_b,
            kind: ProcessedShortcutEventKind::Activated,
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
        let session_id = ShortcutSessionId::new(61);
        let client = Arc::new(TestShortcutClient::new([ShortcutSession {
            id: session_id,
            bindings: Vec::new(),
        }]));
        let sink = Arc::new(TestIntentSink::new());
        let adapter = ShortcutAdapter::new_with_client(sink, client.clone());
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
        let session_id = ShortcutSessionId::new(62);
        let client = Arc::new(TestShortcutClient::new([ShortcutSession {
            id: session_id,
            bindings: vec![show_search_binding("Ctrl+Space")],
        }]));
        let sink = Arc::new(TestIntentSink::new());
        let adapter = ShortcutAdapter::new_with_client(sink.clone(), client.clone());
        adapter.initialize().await.unwrap();

        client.emit(ShortcutEvent::Activated {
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
