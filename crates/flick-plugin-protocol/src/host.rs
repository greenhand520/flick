//! 插件向宿主发起调用的契约（同步、无阻塞队列）。
//!
//! 这里只放**数据与 trait**，不放任何实现：进程内的实现把调用转成 channel，
//! 进程外的实现把调用转成 IPC 请求。两条路径共用同一个 trait，插件作者写一次。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome, SurfaceSessionId};

use crate::footer::FooterSlot;

/// 插件发起的一次宿主调用。
///
/// **没有「执行任意 action」一项**：action 的行为由它返回的 `ActionOutcome`
/// 决定，插件不该能拉宿主去跑别人的 action——需要插件间协作时走
/// [`flick_domain::CapabilityInvoker`]，那条路径有权限校验。
///
/// 反方向（宿主请插件跑它自己的 action）是 [`HostCall::RunAction`]。
///
/// **也没有关窗口 / 填搜索框 / 写底栏**：那几类在 [`SurfaceHost`] 上有专用方法，
/// 因为它们在进程内是普通的同步写回，不该为此绕一圈消息队列。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// 读插件私有数据（写入走 [`SurfaceHost::data_store`]）。
    PluginDataGet { plugin_id: String, key: String },
    /// 请插件执行它自己的一个动作。
    ///
    /// 这是唯一一个「宿主请插件」的调用，所以它和其他几项方向相反：动作的实现
    /// 在插件进程里，宿主只知道 id。插件用一个 `CallResult` 应答，宿主据此
    /// 决定把用户带到哪——动作返回的 Surface 由宿主转成 `OpenWindow`。
    RunAction {
        /// 动作 id，必须是该插件自己注册的。
        action: String,
    },
}

/// 打开 Surface 时由谁发起（本期只作信息字段，不做权限区分）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceCaller {
    /// 宿主自己打开的（例如首次启动的首页）。
    Host,
    /// 另一个插件打开的。
    Plugin {
        plugin_id: String,
        surface_id: String,
    },
    /// 用户直接打开的。
    User,
}

/// 宿主最终决定的打开方式；插件必须尊重。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfacePlacementMode {
    /// 无边框、置顶、带圆角阴影（默认）。
    Panel,
    /// 普通系统窗口，有标题栏、可移动。
    Window,
}

/// 宿主交给某个 Surface 的一次打开请求。
///
/// **不带** `search_text`、**不带** meta：搜索框文本与 `footer` / `needs_search` /
/// 尺寸都是插件进程自己的状态，宿主不参与，也就不必发一遍。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSurface {
    /// 会话 id，插件在写回宿主时原样带上。
    pub session_id: SurfaceSessionId,
    /// 要打开的 Surface id（`meta` 里声明的那个）。
    pub surface_id: String,
    /// 发起方。
    pub caller: SurfaceCaller,
    /// 打开参数，与 `SurfaceSession.params` 一致。
    pub params: BTreeMap<String, String>,
    /// 宿主最终决定的打开方式。
    pub placement: SurfacePlacementMode,
}

/// 插件可用的宿主能力。
///
/// 每个方法都对应一个宿主侧回调，只是接口方向反过来：插件持有宿主，宿主不再
/// 把回调闭包塞给插件。
///
/// 实现方要保证「方法本身不阻塞」：进程内实现只投递 channel，进程外实现只写
/// socket 并立即返回。插件 UI 线程调用这些方法时不该被宿主拖住。
///
/// **不要求 `Send + Sync`**：进程内的插件界面只活在 UI 线程上，宿主侧的实现
/// 也全是不跨线程的 `Rc` 闭包；硬套 `Arc` 只会逼出 `unsafe impl Send`。跨进程
/// 那一档（`flick-plugin-runner`）自己持有线程安全的实现，由它保证约束。
pub trait SurfaceHost {
    /// 请求宿主关闭当前 Surface。
    fn close(&self);

    /// 导航到另一个 Surface。
    fn navigate(&self, surface_id: &str, params: BTreeMap<String, String>);

    /// 返回上一级。
    fn back(&self);

    /// 按自身内容请求位置与尺寸（逻辑像素）；`None` 表示这一项沿用默认值。
    ///
    /// 两个参数沿用旧回调的名字，实际语义是**（位置，尺寸）**：`min` 是相对
    /// 面板左上角的坐标，`max` 是卡片 / 窗口尺寸。Wayland 下客户端无法设定
    /// toplevel 绝对坐标，独立窗口形态会忽略位置。
    fn resize(&self, min: Option<(f32, f32)>, max: Option<(f32, f32)>);

    /// 在宿主的面板里显示一条提示（`None` 清除）。
    fn notice(&self, text: Option<String>);

    /// 底栏左格：状态 / 结果。`None` 清空。
    ///
    /// 只有声明了 `NativeSurfaceMeta::footer = true` 的 Surface 才生效。
    fn set_status(&self, slot: Option<FooterSlot>);

    /// 底栏中格：信息（报错 / 警告）。`None` 清空。
    ///
    /// 用 [`FooterSlot::warning`] / [`FooterSlot::error`] 决定染色，
    /// [`FooterSlot::info`] 为默认色。
    fn set_message(&self, slot: Option<FooterSlot>);

    /// 底栏右格：快捷键 / 短帮助。`None` 清空。渲染时忽略语气。
    fn set_hint(&self, slot: Option<FooterSlot>);

    /// 投递一次其他宿主调用；`Err` 只表示**本地**投递失败（通道断开、socket
    /// 已关闭），不代表宿主执行失败。
    fn call(&self, call: HostCall) -> Result<(), String>;

    /// 插件私有数据存储；独立进程中由 IPC 实现代理到宿主的数据目录。
    fn data_store(&self) -> Option<Arc<dyn PluginDataStore>>;

    /// 宿主把另一个 action 的结果回填给插件（宿主侧接力 `NeedsInput` 用）。
    ///
    /// 插件收到后按需重新执行自己的逻辑；宿主不解释返回值的语义。
    fn deliver_outcome(&self, outcome: ActionOutcome) -> Result<(), ActionError>;

    /// 取走宿主转发来的 action 结果（插件在自己的渲染循环里取用）。
    fn take_outcome(&self) -> Option<ActionOutcome>;
}

/// 不连任何宿主的 host：所有调用丢弃，数据存储为 `None`。
///
/// 用于单测与独立 demo。
pub struct NoopSurfaceHost;

impl SurfaceHost for NoopSurfaceHost {
    fn close(&self) {}

    fn navigate(&self, _surface_id: &str, _params: BTreeMap<String, String>) {}

    fn back(&self) {}

    fn resize(&self, _min: Option<(f32, f32)>, _max: Option<(f32, f32)>) {}

    fn notice(&self, _text: Option<String>) {}

    fn set_status(&self, _slot: Option<FooterSlot>) {}

    fn set_message(&self, _slot: Option<FooterSlot>) {}

    fn set_hint(&self, _slot: Option<FooterSlot>) {}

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
        host.close();
        host.navigate("other", BTreeMap::new());
        host.back();
        host.resize(None, None);
        host.notice(None);
        host.set_status(None);
        host.set_message(None);
        host.set_hint(None);
    }

    #[test]
    fn open_surface_carries_placement_and_caller() {
        let open = OpenSurface {
            session_id: SurfaceSessionId::new(),
            surface_id: "demo.panel".into(),
            caller: SurfaceCaller::User,
            params: BTreeMap::from([("tab".to_string(), "about".to_string())]),
            placement: SurfacePlacementMode::Window,
        };
        assert_eq!(open.placement, SurfacePlacementMode::Window);
        assert_eq!(open.params["tab"], "about");
    }
}
