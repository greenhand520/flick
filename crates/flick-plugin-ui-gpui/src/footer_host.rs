//! gpui 侧的底栏写回宿主。
//!
//! `flick_plugin_protocol::SurfaceHost` 是插件手里的宿主契约，其中「写底栏三格」
//! 是纯数据写回：不碰窗口、不碰窗口里的其他实体，只改视图自己身上那一小份状态。
//! 内嵌面板与独立窗口共用的是 `DetachedSurfaceView` 本身，所以底栏只有一份
//! 实现：`DetachedSurfaceView::footer_content`。
//!
//! 其余动作（关窗、导航、搜索框、通知、尺寸）仍走
//! 宿主自己的 `Rc<dyn Fn>` 回调，因为它们要碰窗口与实体。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceFooter, SurfaceHost};
use gpui_kit::App;

use crate::FooterSlotFn;

/// 「写某一格」的动作：视图提供，`App` 里改自己的状态再重绘。
pub type WriteSlot = Rc<dyn Fn(&mut App, crate::FooterSlotKind, Option<FooterSlot>)>;

/// 从一份底栏里取出某一格。
pub fn slot_mut(footer: &mut SurfaceFooter, slot: crate::FooterSlotKind) -> &mut Option<FooterSlot> {
    match slot {
        crate::FooterSlotKind::Status => &mut footer.status,
        crate::FooterSlotKind::Message => &mut footer.message,
        crate::FooterSlotKind::Hint => &mut footer.hint,
    }
}

/// 三格写回的公共部分：一次写入 = 改状态 + 重绘，且只在声明了 `footer` 时发生。
///
/// 「写哪一格」用格位（[`crate::FooterSlotKind`]）而不是「取字段的函数」，因为
/// 写回在有些路径上要跨帧（消息里带着格位），函数指针带不过去。
pub struct FooterSlots {
    /// 真正的写入与重绘，由视图提供。
    write: WriteSlot,
}

impl FooterSlots {
    /// `enabled` 为 false（Surface 未声明 `footer`）时写入整条短路：不写状态、
    /// 不重绘、也不打日志——插件会在自己的 `render` 里推送，任何日志都会随
    /// 重绘刷屏。
    pub fn new(enabled: bool, write: WriteSlot) -> Self {
        Self {
            write: if enabled {
                write
            } else {
                Rc::new(|_, _, _| {})
            },
        }
    }

    /// `NativeSurfaceHost` 需要的三个回调。
    pub fn into_fns(self) -> (FooterSlotFn, FooterSlotFn, FooterSlotFn) {
        let status = self.slot(crate::FooterSlotKind::Status);
        let message = self.slot(crate::FooterSlotKind::Message);
        let hint = self.slot(crate::FooterSlotKind::Hint);
        (status, message, hint)
    }

    fn slot(&self, pick: crate::FooterSlotKind) -> FooterSlotFn {
        let write = self.write.clone();
        Rc::new(move |cx, value| (write)(cx, pick, value))
    }
}

/// 「只服务底栏」的宿主：三格直接写共享的 `SurfaceFooter`，再唤醒视图重绘。
///
/// 进程内的 Surface 拿的是 `DeferredHost`（见 `view::deferred_host`），本结构是它
/// 之外的一条独立实现，目前只被单元测试用来锁定「写回 + 唤醒」的语义：底栏是
/// `Arc<Mutex<SurfaceFooter>>` 而不是 `RefCell`，这样将来进程外插件（runner 线程
/// 持有宿主）也能复用同一份写回路径。写入都发生在 UI 线程，锁不会真被争用。
///
/// 其余能力在本结构里是空实现：它们不属于「底栏」这件事。面板与独立窗口各自的
/// `NativeSurfaceHost` 已经覆盖了动作类回调。
#[allow(dead_code)]
pub(crate) struct SharedFooterHost {
    /// 渲染侧要读的那份底栏。
    footer: Arc<Mutex<SurfaceFooter>>,
    /// 写完之后的唤醒：落到 UI 线程上触发一次重绘。
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[allow(dead_code)]
impl SharedFooterHost {
    /// 用一份共享底栏与唤醒回调构造；渲染侧读同一个 `Arc`。
    pub fn new(
        footer: Arc<Mutex<SurfaceFooter>>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self { footer, wake }
    }

    fn write(&self, slot: Option<FooterSlot>, pick: crate::FooterSlotKind) {
        *slot_mut(&mut lock(&self.footer), pick) = slot;
        (self.wake)();
    }
}

impl SurfaceHost for SharedFooterHost {
    fn close(&self) {}

    fn navigate(&self, _surface_id: &str, _params: BTreeMap<String, String>) {}

    fn back(&self) {}

    fn resize(&self, _min: Option<(f32, f32)>, _max: Option<(f32, f32)>) {}

    fn notice(&self, _text: Option<String>) {}

    fn set_status(&self, slot: Option<FooterSlot>) {
        self.write(slot, crate::FooterSlotKind::Status);
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        self.write(slot, crate::FooterSlotKind::Message);
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        self.write(slot, crate::FooterSlotKind::Hint);
    }

    fn call(&self, _call: HostCall) -> Result<(), String> {
        Ok(())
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

#[allow(dead_code)]
/// 取锁：底栏写入只发生在 UI 线程，锁不会真被争用；毒化时沿用内部值，
/// 免得一个 panic 让三格从此写不进去。
fn lock(footer: &Mutex<SurfaceFooter>) -> std::sync::MutexGuard<'_, SurfaceFooter> {
    footer.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*` 之外再加 gpui 的东西：本文件没有 `use gpui_kit::*`，
    // 内置 `#[test]` 才是内置的那个。
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// 未声明 `footer` 的 Surface：三个回调都短路，一次写入都不发生。
    #[test]
    fn disabled_slots_discard_writes() {
        let writes = Rc::new(RefCell::new(0usize));
        let counter = writes.clone();
        let (status, message, hint) = FooterSlots::new(
            false,
            Rc::new(move |_cx, _pick, _value| {
                *counter.borrow_mut() += 1;
            }),
        )
        .into_fns();
        let _ = (status, message, hint);
        assert_eq!(*writes.borrow(), 0, "禁用时整条链都该被短路");
    }

    /// 宿主写回落在共享的 `SurfaceFooter` 上，且每写一次唤醒一次。
    #[test]
    fn shared_host_writes_into_the_shared_footer() {
        let footer = Arc::new(Mutex::new(SurfaceFooter::default()));
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let host = SharedFooterHost::new(
            footer.clone(),
            Arc::new(move || {
                flag.store(true, Ordering::Relaxed);
            }),
        );

        host.set_status(Some(FooterSlot::info("5 个结果")));
        host.set_message(Some(FooterSlot::error("找不到文件")));
        host.set_hint(Some(FooterSlot::info("回车 打开")));
        {
            let footer = lock(&footer);
            assert_eq!(footer.status.as_ref().map(|s| s.text.as_str()), Some("5 个结果"));
            assert_eq!(
                footer.message.as_ref().map(|s| s.tone),
                Some(flick_plugin_protocol::FooterTone::Error)
            );
            assert_eq!(footer.hint.as_ref().map(|s| s.text.as_str()), Some("回车 打开"));
        }
        assert!(woken.load(Ordering::Relaxed), "每次写入都要唤醒重绘");

        // 清空也算一次写入（`None` 是合法的状态）。
        host.set_hint(None);
        assert!(lock(&footer).hint.is_none());
    }
}
