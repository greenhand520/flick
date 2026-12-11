//! 插件向宿主发起调用的契约（同步、无阻塞队列）。
//!
//! 这里只放**数据与 trait**，不放任何实现：进程内的实现把调用转成 channel，
//! 进程外的实现把调用转成 IPC 请求。两条路径共用同一个 trait，插件作者写一次。

use std::collections::BTreeMap;
use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome, SurfaceSessionId};

/// 插件发起的一次宿主调用。
///
/// **没有「执行任意 action」一项**：action 的行为由它返回的 `ActionOutcome`
/// 决定，插件不该能拉宿主去跑别人的 action——需要插件间协作时走
/// [`flick_domain::CapabilityInvoker`]，那条路径有权限校验。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCall {
    /// 用系统默认程序打开链接。
    OpenUrl { url: String },
    /// 发一条桌面通知。
    Notify { title: String, body: String },
    /// 请求宿主打开另一个插件注册的 Surface。
    OpenSurface {
        plugin_id: String,
        surface_id: String,
        params: BTreeMap<String, String>,
    },
    /// 把自己的 Surface 会话关掉。
    CloseSurface { session_id: SurfaceSessionId },
    /// 读插件私有数据（写入走 [`SurfaceHost::data_store`]）。
    PluginDataGet { plugin_id: String, key: String },
}

/// 插件可用的宿主能力。
///
/// 实现方要保证「方法本身不阻塞」：进程内实现只投递 channel，进程外实现只写
/// socket 并立即返回。插件 UI 线程调用这些方法时不该被宿主拖住。
pub trait SurfaceHost: Send + Sync {
    /// 投递一次宿主调用；`Err` 只表示**本地**投递失败（通道断开、socket 已
    /// 关闭），不代表宿主执行失败。
    fn call(&self, call: HostCall) -> Result<(), String>;

    /// 插件私有数据存储；独立进程中由 IPC 实现代理到宿主的数据目录。
    fn data_store(&self) -> Option<Arc<dyn PluginDataStore>>;

    /// 让宿主把一个 action 的结果回填到插件（宿主侧接力 `NeedsInput` 用）。
    ///
    /// 插件收到后按需重新执行自己的逻辑；宿主不解释返回值的语义。
    fn deliver_outcome(&self, outcome: ActionOutcome) -> Result<(), ActionError>;

    /// 宿主转发来的 action 结果（插件在自己的渲染循环里取用）。
    fn take_outcome(&self) -> Option<ActionOutcome>;
}

/// 不连任何宿主的 host：所有调用 `Ok(())` 后丢弃，数据存储为 `None`。
///
/// 用于单测与独立 demo。
pub struct NoopSurfaceHost;

impl SurfaceHost for NoopSurfaceHost {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_host_accepts_every_call() {
        let host = NoopSurfaceHost;
        assert!(host.call(HostCall::OpenUrl { url: "x".into() }).is_ok());
        assert!(host.data_store().is_none());
        assert!(host.take_outcome().is_none());
    }
}
