//! 插件进程侧的 [`SurfaceHost`]：每条调用都变成一帧发往宿主。
//!
//! 进程内插件拿到的是宿主直接塞进来的 `Rc` 闭包；进程外插件只能看着一条
//! socket，于是这里把同一组能力翻译成线消息。两者的语义差别只有一处数据
//! 存储——见 [`IpcSurfaceHost::data_store`]。
//!
//! [`SurfaceHost`]: flick_plugin_protocol::SurfaceHost

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome, SurfaceSessionId};
use flick_plugin_ipc::{FooterSlotKind, PluginMessage};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};
use tokio::sync::mpsc::UnboundedSender;

/// 一个窗口中插件可用的宿主能力。
///
/// 通道无界且只成功入队：宿主能力全是单向请求，插件 UI 线程因此永远不会被
/// 宿主阻塞。发送失败只表示进程正在退出，丢掉即可——此时再报错也没人看。
#[derive(Clone)]
pub struct IpcSurfaceHost {
    session_id: SurfaceSessionId,
    tx: UnboundedSender<PluginMessage>,
}

impl IpcSurfaceHost {
    /// 绑定到某个窗口会话的宿主能力。
    pub fn new(session_id: SurfaceSessionId, tx: UnboundedSender<PluginMessage>) -> Self {
        Self { session_id, tx }
    }

    fn send(&self, message: PluginMessage) {
        // 接收端只在进程退出时消失；那时这条帧本来就送不出去。
        let _ = self.tx.send(message);
    }
}

impl std::fmt::Debug for IpcSurfaceHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpcSurfaceHost")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl SurfaceHost for IpcSurfaceHost {
    fn close(&self) {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::CloseWindow,
        });
    }

    fn navigate(&self, surface_id: &str, params: std::collections::BTreeMap<String, String>) {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::Navigate {
                surface_id: surface_id.to_string(),
                params,
            },
        });
    }

    fn back(&self) {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::Back,
        });
    }

    fn resize(&self, min: Option<(f32, f32)>, max: Option<(f32, f32)>) {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::Resize { min, max },
        });
    }

    fn notice(&self, text: Option<String>) {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::Notice { text },
        });
    }

    fn set_status(&self, slot: Option<FooterSlot>) {
        self.send(PluginMessage::Footer {
            session_id: self.session_id,
            slot: FooterSlotKind::Status,
            value: slot,
        });
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        self.send(PluginMessage::Footer {
            session_id: self.session_id,
            slot: FooterSlotKind::Message,
            value: slot,
        });
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        self.send(PluginMessage::Footer {
            session_id: self.session_id,
            slot: FooterSlotKind::Hint,
            value: slot,
        });
    }

    fn call(&self, call: HostCall) -> Result<(), String> {
        self.send(PluginMessage::Request {
            session_id: self.session_id,
            request: flick_plugin_ipc::PluginRequest::Call { call },
        });
        Ok(())
    }

    fn data_store(&self) -> Option<std::sync::Arc<dyn PluginDataStore>> {
        // 进程外的数据存储要跨进程代理，本期未接；返回 `None` 让插件按
        // 「无持久化」降级，而不是拿到一个行为不完整的假存储。
        None
    }

    fn deliver_outcome(&self, outcome: ActionOutcome) -> Result<(), ActionError> {
        // 插件侧还没有把结果写回宿主的线消息形态（宿主 → 插件的
        // `HostMessage::Outcome` 只覆盖反方向）。真的接上之前先记一笔，
        // 免得插件的动作结果无声消失——那会让「点了没反应」变成幽灵 bug。
        tracing::warn!(?outcome, "插件动作结果暂未回填到宿主");
        Ok(())
    }

    fn take_outcome(&self) -> Option<ActionOutcome> {
        // 结果直接过线交给宿主，插件侧不留副本。
        None
    }
}

#[cfg(test)]
mod tests {
    use flick_plugin_protocol::{FooterSlot, FooterTone};

    use super::*;

    #[test]
    fn footer_writes_become_footer_messages() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let session = SurfaceSessionId::new();
        let host = IpcSurfaceHost::new(session, tx);
        host.set_message(Some(FooterSlot::error("打不开")));
        match rx.try_recv().expect("应有一条消息") {
            PluginMessage::Footer {
                session_id,
                slot,
                value,
            } => {
                assert_eq!(session_id, session);
                assert!(matches!(slot, FooterSlotKind::Message));
                let value = value.expect("应带内容");
                assert_eq!(value.text, "打不开");
                assert!(matches!(value.tone, FooterTone::Error));
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }

    #[test]
    fn clearing_a_slot_sends_none() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let host = IpcSurfaceHost::new(SurfaceSessionId::new(), tx);
        host.set_status(None);
        match rx.try_recv().expect("应有一条消息") {
            PluginMessage::Footer { value, .. } => assert!(value.is_none()),
            other => panic!("意外的消息：{other:?}"),
        }
    }

    /// `call` 返回 `Ok` 表示「已投递」，不是「宿主已完成」——插件的
    /// `Result` 语义依赖这一点，写反会让插件以为调用失败了。
    #[test]
    fn call_is_delivered_and_reported_ok() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let host = IpcSurfaceHost::new(SurfaceSessionId::new(), tx);
        let call = HostCall::OpenUrl {
            url: "https://example.com".into(),
        };
        assert!(host.call(call.clone()).is_ok());
        match rx.try_recv().expect("应有一条消息") {
            PluginMessage::Request { request, .. } => {
                assert_eq!(request, flick_plugin_ipc::PluginRequest::Call { call });
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }
}
