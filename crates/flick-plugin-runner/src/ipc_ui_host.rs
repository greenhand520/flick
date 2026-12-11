//! 把协议层的 [`SurfaceHost`] 接到插件进程的 gpui 线程上。
//!
//! 视图（[`crate::detached::DetachedSurfaceView`]）执行被推迟的宿主调用时，
//! 需要一份「能落到某个东西上」的出口。进程内插件那份出口是宿主的回调闭包；
//! 进程外插件这里换成 [`IpcHost`]——它把调用攒进自己的队列，等 UI 线程这一帧
//! 结束，再由 [`crate::ui_loop::UiLoop`] 取走发成帧。
//!
//! 为什么还要一层队列而不直接 `send`：视图手里的出口必须同步返回，而发帧要
//! await。攒起来、帧末统一交给异步写，是这条链上唯一不让主线程停等的位置。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome, UiToHost};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};

/// 底栏三格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterSlotKind {
    /// 左格：状态 / 结果数量。
    Status,
    /// 中格：信息（报错、警告）。
    Message,
    /// 右格：快捷键 / 短帮助。
    Hint,
}

/// 一条待发的窗口命令。
///
/// 不复用 [`HostCall`]：那边是「宿主可能执行的跨插件动作」，这边还有关窗、返回、
/// 尺寸这些只对当前窗口有意义的事，混进 `HostCall` 会让那条协议长出窗口细节。
#[derive(Debug, Clone, PartialEq)]
pub enum WindowCommand {
    /// 关窗。
    Close,
    /// 导航到同一插件的另一个 Surface。
    Navigate {
        /// 目标 Surface id。
        surface_id: String,
        /// 目标参数。
        params: BTreeMap<String, String>,
    },
    /// 返回上一级。
    Back,
    /// 请求新尺寸；`None` 表示沿用当前值。
    Resize {
        /// 期望尺寸（内容区）。
        size: Option<(f32, f32)>,
    },
    /// 提示文字；`None` 清除。
    Notice(Option<String>),
    /// 底栏某一格；`None` 清除。
    Footer {
        /// 哪一格。
        slot: FooterSlotKind,
        /// 内容。
        value: Option<FooterSlot>,
    },
    /// 一次宿主调用。
    Call(HostCall),
}

/// 插件进程侧的一份宿主出口，每个窗口一份。
///
/// 一份对应一扇窗：底栏三格与窗口命令都该回到**那扇窗**里，混在一起分不清是谁
/// 在说话。
#[derive(Default)]
pub struct IpcHost {
    queue: RefCell<Vec<WindowCommand>>,
}

impl std::fmt::Debug for IpcHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpcHost")
            .field("queued", &self.queue.borrow().len())
            .finish()
    }
}

impl IpcHost {
    /// 新建一份空出口。
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// 取走全部待发命令。
    pub fn take(&self) -> Vec<WindowCommand> {
        std::mem::take(&mut self.queue.borrow_mut())
    }

    fn push(&self, command: WindowCommand) {
        self.queue.borrow_mut().push(command);
    }
}

impl SurfaceHost for IpcHost {
    fn close(&self) {
        self.push(WindowCommand::Close);
    }

    fn navigate(&self, surface_id: &str, params: BTreeMap<String, String>) {
        self.push(WindowCommand::Navigate {
            surface_id: surface_id.to_string(),
            params,
        });
    }

    fn back(&self) {
        self.push(WindowCommand::Back);
    }

    fn resize(&self, _min: Option<(f32, f32)>, max: Option<(f32, f32)>) {
        // 协议里两个参数是「（位置，尺寸）」；插件进程不决定自己在屏幕上的位置
        // （Wayland 下更本无从决定），所以只看尺寸那一半。
        self.push(WindowCommand::Resize { size: max });
    }

    fn notice(&self, text: Option<String>) {
        self.push(WindowCommand::Notice(text));
    }

    fn set_status(&self, slot: Option<FooterSlot>) {
        self.push(WindowCommand::Footer {
            slot: FooterSlotKind::Status,
            value: slot,
        });
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        self.push(WindowCommand::Footer {
            slot: FooterSlotKind::Message,
            value: slot,
        });
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        self.push(WindowCommand::Footer {
            slot: FooterSlotKind::Hint,
            value: slot,
        });
    }

    fn call(&self, call: HostCall) -> Result<(), String> {
        self.push(WindowCommand::Call(call));
        Ok(())
    }

    fn data_store(&self) -> Option<Arc<dyn PluginDataStore>> {
        // 私有数据存在宿主那侧，插件进程没有本地副本可给。
        None
    }

    fn deliver_outcome(&self, outcome: ActionOutcome) -> Result<(), ActionError> {
        // 与 `IpcSurfaceHost` 同一处缺口：宿主 → 插件的 `HostMessage::Outcome`
        // 还没接到插件进程的动作表上，先记一笔，别让结果无声消失。
        tracing::warn!(?outcome, "插件动作结果暂未回填到宿主");
        Ok(())
    }

    fn take_outcome(&self) -> Option<ActionOutcome> {
        // 结果直接过线交给宿主，插件侧不留副本。
        None
    }
}

/// 把视图发出的 [`UiToHost`] 翻成线上帧。
///
/// 视图直接往 `surface_tx` 里塞的那几种（关窗、导航、返回、提示）由这里转；
/// 其余事件视图不会自己发，返回 `None` 即可忽略。
pub fn ui_event_to_message(
    session_id: flick_domain::SurfaceSessionId,
    event: &UiToHost,
) -> Option<flick_plugin_ipc::PluginMessage> {
    use flick_plugin_ipc::{PluginMessage, PluginRequest};
    let request = match event {
        UiToHost::SurfaceClosed { .. } => PluginRequest::CloseWindow,
        UiToHost::SurfaceNavigate {
            plugin_id,
            surface_id,
            params,
            ..
        } => {
            if plugin_id.is_empty() {
                PluginRequest::Navigate {
                    surface_id: surface_id.clone(),
                    params: params.clone(),
                }
            } else {
                // 跨插件跳转只有宿主能裁决，交给审批通道。
                PluginRequest::Call {
                    call: HostCall::OpenSurface {
                        plugin_id: plugin_id.clone(),
                        surface_id: surface_id.clone(),
                        params: params.clone(),
                    },
                }
            }
        }
        UiToHost::SurfaceBack { .. } => PluginRequest::Back,
        UiToHost::Notice { message } => PluginRequest::Notice {
            text: Some(message.clone()),
        },
        _ => return None,
    };
    Some(PluginMessage::Request {
        session_id,
        request,
    })
}

/// 把 [`WindowCommand`] 翻成线上帧。
pub fn command_to_message(
    session_id: flick_domain::SurfaceSessionId,
    command: &WindowCommand,
) -> Vec<flick_plugin_ipc::PluginMessage> {
    use flick_plugin_ipc::{FooterSlotKind as WireSlotKind, PluginMessage, PluginRequest};
    let request = match command {
        WindowCommand::Close => PluginRequest::CloseWindow,
        WindowCommand::Navigate { surface_id, params } => PluginRequest::Navigate {
            surface_id: surface_id.clone(),
            params: params.clone(),
        },
        WindowCommand::Back => PluginRequest::Back,
        WindowCommand::Resize { size } => PluginRequest::Resize {
            min: None,
            max: *size,
        },
        WindowCommand::Notice(text) => PluginRequest::Notice { text: text.clone() },
        WindowCommand::Call(call) => PluginRequest::Call { call: call.clone() },
        // 底栏走独立的消息类型：它是要「改某一格」，不是一条窗口命令。
        WindowCommand::Footer { slot, value } => {
            let slot = match slot {
                FooterSlotKind::Status => WireSlotKind::Status,
                FooterSlotKind::Message => WireSlotKind::Message,
                FooterSlotKind::Hint => WireSlotKind::Hint,
            };
            return vec![PluginMessage::Footer {
                session_id,
                slot,
                value: value.clone(),
            }];
        }
    };
    vec![PluginMessage::Request {
        session_id,
        request,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::SurfaceSessionId;
    use flick_plugin_ipc::{FooterSlotKind as WireSlotKind, PluginMessage, PluginRequest};
    use flick_plugin_protocol::FooterSlot;

    fn session() -> SurfaceSessionId {
        SurfaceSessionId::new()
    }

    /// 关窗：一条请求帧，会话原样带回。
    #[test]
    fn close_becomes_a_close_window_request() {
        let host = IpcHost::new();
        host.close();
        let session = session();
        let messages = host
            .take()
            .iter()
            .flat_map(|command| command_to_message(session, command))
            .collect::<Vec<_>>();
        assert_eq!(
            messages,
            vec![PluginMessage::Request {
                session_id: session,
                request: PluginRequest::CloseWindow,
            }]
        );
    }

    /// 底栏不走 `Request`：它是「改某一格」的独立消息。
    #[test]
    fn footer_slots_become_footer_messages() {
        let host = IpcHost::new();
        host.set_status(Some(FooterSlot::info("3 个结果")));
        host.set_hint(None);
        let session = session();
        let messages = host
            .take()
            .iter()
            .flat_map(|command| command_to_message(session, command))
            .collect::<Vec<_>>();
        match &messages[0] {
            PluginMessage::Footer { slot, value, .. } => {
                assert!(matches!(slot, WireSlotKind::Status));
                assert_eq!(value.as_ref().expect("应有内容").text, "3 个结果");
            }
            other => panic!("意外的消息：{other:?}"),
        }
        match &messages[1] {
            PluginMessage::Footer { slot, value, .. } => {
                assert!(matches!(slot, WireSlotKind::Hint));
                assert!(value.is_none());
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }

    /// 尺寸请求只取尺寸那一半，位置在这条链上没有意义。
    #[test]
    fn resize_keeps_only_the_size() {
        let host = IpcHost::new();
        host.resize(Some((10.0, 10.0)), Some((640.0, 480.0)));
        let session = session();
        let messages = host
            .take()
            .iter()
            .flat_map(|command| command_to_message(session, command))
            .collect::<Vec<_>>();
        match &messages[0] {
            PluginMessage::Request {
                request: PluginRequest::Resize { min, max },
                ..
            } => {
                assert!(min.is_none());
                assert_eq!(*max, Some((640.0, 480.0)));
            }
            other => panic!("意外的消息：{other:?}"),
        }
    }

    /// 视图自己发的导航事件也要能翻成帧；跨插件目标走审批通道。
    #[test]
    fn ui_events_become_frames() {
        use std::collections::BTreeMap;

        let session = session();
        let same_plugin = ui_event_to_message(
            session,
            &UiToHost::SurfaceNavigate {
                from_session_id: session,
                plugin_id: String::new(),
                surface_id: "page".into(),
                params: BTreeMap::new(),
            },
        )
        .expect("应转成帧");
        assert!(matches!(
            same_plugin,
            PluginMessage::Request {
                request: PluginRequest::Navigate { .. },
                ..
            }
        ));

        let cross = ui_event_to_message(
            session,
            &UiToHost::SurfaceNavigate {
                from_session_id: session,
                plugin_id: "other".into(),
                surface_id: "page".into(),
                params: BTreeMap::new(),
            },
        )
        .expect("应转成帧");
        assert!(matches!(
            cross,
            PluginMessage::Request {
                request: PluginRequest::Call { .. },
                ..
            }
        ));

        // 与窗口无关的事件不生产帧。
        assert!(
            ui_event_to_message(
                session,
                &UiToHost::SearchPanelClosed
            )
            .is_none()
        );
    }
}
