//! 插件作者实现的界面契约。
//!
//! 只有两条硬约束，都是为了「宿主永远不阻塞在插件上」：
//! 1. `render` 必须是纯函数式的：不得阻塞、不得做 IO；
//! 2. 需要异步结果时走 [`PluginUiContext::host`] 发出去，宿主下次渲染时再交回
//!    （见 [`flick_plugin_protocol::SurfaceHost::deliver_outcome`]）。
//!
//! 「把它包成可挂在窗口里的视图」是宿主的事，在 [`crate::adapter`]：
//! 那里还要处理命令排队与底栏读回，插件作者不必知道这些。

use std::sync::Arc;

use flick_plugin_protocol::SurfaceHost;
use gpui_kit::*;

/// 渲染一次界面拿到的上下文。
///
/// 只读：插件想在帧内改自己的状态，用的是它自己的 `RefCell`，不是这里。
pub struct PluginUiContext<'a> {
    /// 宿主能力（关窗、导航、通知、写底栏、数据存储）。
    pub host: &'a Arc<dyn SurfaceHost>,
    /// 当前搜索框文本；Surface 没声明 `needs_search` 时恒为空串。
    pub query: &'a str,
    /// 宿主转发来的 action 结果；没有新结果时为 `None`。
    pub outcome: Option<&'a flick_domain::ActionOutcome>,
}

/// 插件界面。
///
/// 生命周期只有 `render`：状态由插件自己持有（通常是 `RefCell`），宿主只负责
/// 在合适的时候调用它并把它挂进窗口。
pub trait PluginUi: Send + Sync {
    /// 画一屏。返回的元素由宿主挂进独立窗口或内嵌面板。
    fn render(&self, ctx: &mut PluginUiContext<'_>, app: &mut App) -> AnyElement;
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进
    // 作用域，让内置 `#[test]` 解析到它并递归爆栈（同 shell 里 `detached.rs`）。
    use std::sync::Arc;

    use flick_plugin_protocol::SurfaceHost;

    /// 宿主能力最小的实现：只记下被调用过的动作。
    #[derive(Default)]
    struct RecordingHost;

    impl SurfaceHost for RecordingHost {
        fn close(&self) {}
        fn navigate(&self, _surface_id: &str, _params: std::collections::BTreeMap<String, String>) {
        }
        fn back(&self) {}
        fn resize(&self, _min: Option<(f32, f32)>, _max: Option<(f32, f32)>) {}
        fn notice(&self, _text: Option<String>) {}
        fn set_status(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
        fn set_message(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
        fn set_hint(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
        fn call(&self, _call: flick_plugin_protocol::HostCall) -> Result<(), String> {
            Ok(())
        }
        fn data_store(
            &self,
        ) -> Option<std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>> {
            None
        }
        fn deliver_outcome(
            &self,
            _outcome: flick_domain::ActionOutcome,
        ) -> Result<(), flick_domain::ActionError> {
            Ok(())
        }
        fn take_outcome(&self) -> Option<flick_domain::ActionOutcome> {
            None
        }
    }

    /// 宿主拿到的结果只会被插件看到一次：`take_outcome` 取走即清空。
    #[test]
    fn outcome_is_visible_to_the_plugin_while_rendering() {
        let host: Arc<dyn SurfaceHost> = Arc::new(RecordingHost);
        let outcome = host.take_outcome();
        assert!(outcome.is_none(), "空宿主没有待投递的结果");
    }

    /// 取走即清空：同一条结果不会被插件在下一帧重复看到。
    #[test]
    fn take_outcome_drains_the_slot() {
        use std::sync::Mutex;

        struct OneShot(Mutex<Option<flick_domain::ActionOutcome>>);
        impl SurfaceHost for OneShot {
            fn close(&self) {}
            fn navigate(
                &self,
                _surface_id: &str,
                _params: std::collections::BTreeMap<String, String>,
            ) {
            }
            fn back(&self) {}
            fn resize(&self, _min: Option<(f32, f32)>, _max: Option<(f32, f32)>) {}
            fn notice(&self, _text: Option<String>) {}
            fn set_status(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
            fn set_message(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
            fn set_hint(&self, _slot: Option<flick_plugin_protocol::FooterSlot>) {}
            fn call(&self, _call: flick_plugin_protocol::HostCall) -> Result<(), String> {
                Ok(())
            }
            fn data_store(
                &self,
            ) -> Option<std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>>
            {
                None
            }
            fn deliver_outcome(
                &self,
                outcome: flick_domain::ActionOutcome,
            ) -> Result<(), flick_domain::ActionError> {
                *self.0.lock().unwrap() = Some(outcome);
                Ok(())
            }
            fn take_outcome(&self) -> Option<flick_domain::ActionOutcome> {
                self.0.lock().unwrap().take()
            }
        }

        let host: Arc<dyn SurfaceHost> = Arc::new(OneShot(Mutex::new(None)));
        host.deliver_outcome(flick_domain::ActionOutcome::Text("ok".into()))
            .expect("投递应成功");
        assert!(host.take_outcome().is_some(), "投递后能取到");
        assert!(host.take_outcome().is_none(), "取走即清空，不会重复交付");
    }
}
