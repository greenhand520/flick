//! 把宿主那套 `Rc<dyn Fn(&mut App, …)>` 回调包成协议层的 [`SurfaceHost`]。
//!
//! 两个视图（内嵌面板、独立窗口）都要给插件一份 `SurfaceHost`，而它们手上的
//! 回调全是「要 `&mut App`」的闭包。插件在自身 `render` 里调用宿主时**拿不到**
//! `&mut App`，此刻视图实体也正被借用——所以调用先排进队列，由视图在渲染结束
//! 后取出执行。
//!
//! 这样插件只看见一份稳定契约，两个视图共用同一套记账逻辑，差别只在「谁来
//! 执行这些调用」。

use std::cell::RefCell;
use std::rc::Rc;
use std::collections::BTreeMap;
use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};

use crate::NativeSurfaceHost;

/// 一次被推迟的宿主调用。
#[derive(Debug, Clone, PartialEq)]
pub enum DeferredCall {
    /// 关闭当前 Surface。
    Close,
    /// 导航到 `(plugin_id, surface_id, params)`。
    Navigate {
        /// 目标 Surface 所属插件。
        plugin_id: String,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 参数。
        params: BTreeMap<String, String>,
    },
    /// 返回上一级。
    Back,
    /// 请求几何：`(位置, 尺寸)`，即协议 `resize` 的两个参数（位置在前）。
    Resize {
        /// 相对面板左上角的坐标。
        position: Option<(f32, f32)>,
        /// 卡片 / 窗口尺寸。
        size: Option<(f32, f32)>,
    },
    /// 面板内提示。
    Notice(String),
    /// 写底栏某一格。
    Footer {
        /// 左 / 中 / 右。
        slot: FooterSlotKind,
        /// 内容；`None` 清空。
        value: Option<FooterSlot>,
    },
    /// 用系统默认程序打开链接。
    OpenUrl(String),
    /// 发桌面通知。
    DesktopNotify {
        /// 标题。
        title: String,
        /// 正文。
        body: String,
    },
}

/// 底栏三格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterSlotKind {
    /// 左格：状态 / 结果。
    Status,
    /// 中格：信息（报错、警告）。
    Message,
    /// 右格：快捷键 / 短帮助。
    Hint,
}

/// 一次 flush 里同一格被写多次时只留最后一次。
///
/// 插件常把底栏当状态机用（先写状态、再写提示），逐条执行会让宿主白白重绘
/// 中间态；合并后一次到位。
#[derive(Debug, Default)]
pub struct SlotPicker {
    status: Option<Option<FooterSlot>>,
    message: Option<Option<FooterSlot>>,
    hint: Option<Option<FooterSlot>>,
}

impl SlotPicker {
    /// 记下一次写入。
    pub fn push(&mut self, slot: FooterSlotKind, value: Option<FooterSlot>) {
        match slot {
            FooterSlotKind::Status => self.status = Some(value),
            FooterSlotKind::Message => self.message = Some(value),
            FooterSlotKind::Hint => self.hint = Some(value),
        }
    }

    /// 取出最终结果，按「状态 / 信息 / 提示」顺序。
    pub fn finish(self) -> Vec<(FooterSlotKind, Option<FooterSlot>)> {
        let mut out = Vec::new();
        if let Some(value) = self.status {
            out.push((FooterSlotKind::Status, value));
        }
        if let Some(value) = self.message {
            out.push((FooterSlotKind::Message, value));
        }
        if let Some(value) = self.hint {
            out.push((FooterSlotKind::Hint, value));
        }
        out
    }
}

/// 排队中的宿主出口。
///
/// `run` 是「谁来执行」：视图每帧把它给出的队列取空即可。这里只负责记账，
/// 不碰窗口——所以它在 `render` 期间被调用是安全的。
pub struct DeferredHost {
    /// 回调版出口；从外部注入出口时它是空的。
    callbacks: NativeSurfaceHost,
    /// 外部出口：进程外插件就是它。
    host: Option<Rc<dyn SurfaceHost>>,
    queue: RefCell<Vec<DeferredCall>>,
}

impl std::fmt::Debug for DeferredHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredHost")
            .field("queued", &self.queue.borrow().len())
            .finish()
    }
}

impl DeferredHost {
    /// 用一份宿主回调构造。
    pub fn new(callbacks: NativeSurfaceHost) -> Self {
        Self {
            callbacks,
            host: None,
            queue: RefCell::new(Vec::new()),
        }
    }

    /// 用一份现成的出口构造（进程外插件走这条）。
    ///
    /// 此时没有回调可执行：调用照样排队，取走后由调用方交给自己的出口。
    pub fn with_host(host: Rc<dyn SurfaceHost>) -> Self {
        Self {
            callbacks: NativeSurfaceHost::noop(),
            host: Some(host),
            queue: RefCell::new(Vec::new()),
        }
    }

    /// 外部出口；回调版视图拿到的是 `None`。
    pub fn host(&self) -> Option<Rc<dyn SurfaceHost>> {
        self.host.clone()
    }

    /// 是否挂着外部出口。
    pub fn is_forwarding(&self) -> bool {
        self.host.is_some()
    }

    /// 取走全部排队调用；视图在渲染结束后逐条执行。
    pub fn take(&self) -> Vec<DeferredCall> {
        std::mem::take(&mut self.queue.borrow_mut())
    }

    /// 宿主回调本体：执行时由视图持有 `&mut App`。
    pub fn callbacks(&self) -> &NativeSurfaceHost {
        &self.callbacks
    }

    fn push(&self, call: DeferredCall) {
        self.queue.borrow_mut().push(call);
    }
}

impl SurfaceHost for DeferredHost {
    fn close(&self) {
        self.push(DeferredCall::Close);
    }

    fn navigate(&self, surface_id: &str, params: BTreeMap<String, String>) {
        // 协议不带宽的插件 id：语义是「当前插件的另一个 Surface」，目标插件由
        // 宿主按会话补全，可见地留空。
        self.push(DeferredCall::Navigate {
            plugin_id: String::new(),
            surface_id: surface_id.to_string(),
            params,
        });
    }

    fn back(&self) {
        self.push(DeferredCall::Back);
    }

    fn resize(&self, min: Option<(f32, f32)>, max: Option<(f32, f32)>) {
        // 协议的两个参数沿用旧回调的名字，实际语义是（位置，尺寸）：宿主那侧
        // `resize(cx, 位置, 尺寸)` 就是这么解释的，这里原样传下去。
        self.push(DeferredCall::Resize {
            position: min,
            size: max,
        });
    }

    fn notice(&self, text: Option<String>) {
        if let Some(text) = text {
            self.push(DeferredCall::Notice(text));
        }
    }

    fn set_status(&self, slot: Option<FooterSlot>) {
        self.push(DeferredCall::Footer {
            slot: FooterSlotKind::Status,
            value: slot,
        });
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        self.push(DeferredCall::Footer {
            slot: FooterSlotKind::Message,
            value: slot,
        });
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        self.push(DeferredCall::Footer {
            slot: FooterSlotKind::Hint,
            value: slot,
        });
    }

    fn call(&self, call: HostCall) -> Result<(), String> {
        match call {
            HostCall::OpenUrl { url } => {
                self.push(DeferredCall::OpenUrl(url));
                Ok(())
            }
            HostCall::Notify { title, body } => {
                self.push(DeferredCall::DesktopNotify { title, body });
                Ok(())
            }
            HostCall::OpenSurface {
                plugin_id,
                surface_id,
                params,
            } => {
                self.push(DeferredCall::Navigate {
                    plugin_id,
                    surface_id,
                    params,
                });
                Ok(())
            }
            HostCall::PluginDataGet { plugin_id, key } => {
                Err(format!("插件 {plugin_id} 的 `{key}` 请通过 data_store 读取"))
            }
            // 视图侧不会请宿主替它跑动作：动作本来就跑在这一侧。
            HostCall::RunAction { action } => Err(format!("视图不能代跑动作：{action}")),
        }
    }

    fn data_store(&self) -> Option<Arc<dyn PluginDataStore>> {
        None
    }

    fn deliver_outcome(&self, _outcome: ActionOutcome) -> Result<(), ActionError> {
        Ok(())
    }

    fn take_outcome(&self) -> Option<ActionOutcome> {
        None
    }
}

#[cfg(test)]
mod tests {
    // 不 `use super::*`：父模块没有通配导入，但保持与其它视图测试一致，
    // 免得 gpui 的 `test` 宏遮蔽内置 `#[test]`。
    use super::{DeferredCall, DeferredHost, FooterSlotKind, SlotPicker};
    use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};
    use crate::NativeSurfaceHost;

    /// 只记调用、不执行：本模块只验证「攒了哪些调用」。
    fn host() -> DeferredHost {
        DeferredHost::new(NativeSurfaceHost::noop())
    }

    #[test]
    fn plugin_calls_are_queued_not_executed() {
        let host = host();
        host.close();
        host.back();
        host.notice(Some("提示".into()));
        let calls = host.take();
        assert_eq!(
            calls,
            vec![
                DeferredCall::Close,
                DeferredCall::Back,
                DeferredCall::Notice("提示".into()),
            ]
        );
        assert!(host.take().is_empty(), "取走之后队列要清空");
    }

    #[test]
    fn footer_slots_keep_their_identity() {
        let host = host();
        host.set_status(Some(FooterSlot::info("5 个结果")));
        host.set_hint(Some(FooterSlot::info("回车 打开")));
        let calls = host.take();
        assert!(matches!(
            calls[0],
            DeferredCall::Footer {
                slot: FooterSlotKind::Status,
                ..
            }
        ));
        assert!(matches!(
            calls[1],
            DeferredCall::Footer {
                slot: FooterSlotKind::Hint,
                ..
            }
        ));
    }

    #[test]
    fn host_calls_become_deferred_calls() {
        let host = host();
        host.call(HostCall::OpenUrl {
            url: "https://example.com".into(),
        })
        .expect("打开链接可以排队");
        host.call(HostCall::Notify {
            title: "标题".into(),
            body: "正文".into(),
        })
        .expect("桌面通知可以排队");
        assert!(host
            .call(HostCall::PluginDataGet {
                plugin_id: "demo".into(),
                key: "k".into(),
            })
            .is_err(),);
        let calls = host.take();
        assert_eq!(calls.len(), 2);
        assert!(matches!(calls[0], DeferredCall::OpenUrl(_)));
        assert!(matches!(calls[1], DeferredCall::DesktopNotify { .. }));
    }

    #[test]
    fn slot_picker_keeps_only_the_last_write_per_slot() {
        let mut picker = SlotPicker::default();
        picker.push(FooterSlotKind::Status, Some(FooterSlot::info("旧")));
        picker.push(FooterSlotKind::Status, Some(FooterSlot::info("新")));
        picker.push(FooterSlotKind::Message, None);
        let out = picker.finish();
        assert_eq!(out.len(), 2, "只写过信息的格子不该凭空多出一条");
        assert_eq!(out[0].0, FooterSlotKind::Status);
        assert_eq!(
            out[0].1.as_ref().map(|slot| slot.text.as_str()),
            Some("新"),
            "同一格写两次只留最后一次"
        );
        assert_eq!(out[1], (FooterSlotKind::Message, None));
    }

    #[test]
    fn slot_picker_orders_status_message_hint() {
        let mut picker = super::SlotPicker::default();
        picker.push(FooterSlotKind::Hint, Some(FooterSlot::info("esc 关闭")));
        picker.push(FooterSlotKind::Status, Some(FooterSlot::info("2 个结果")));
        picker.push(FooterSlotKind::Message, Some(FooterSlot::warning("同名文件已存在")));
        let order: Vec<_> = picker.finish().iter().map(|(slot, _)| *slot).collect();
        assert_eq!(
            order,
            vec![
                FooterSlotKind::Status,
                FooterSlotKind::Message,
                FooterSlotKind::Hint
            ]
        );
    }

    #[test]
    fn navigate_without_plugin_id_is_marked_empty() {
        let host = host();
        host.navigate("other.page", Default::default());
        let calls = host.take();
        assert!(matches!(
            &calls[0],
            DeferredCall::Navigate { plugin_id, surface_id, .. }
                if plugin_id.is_empty() && surface_id == "other.page"
        ));
    }
}
