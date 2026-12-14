//! 延迟执行：把插件排进队列的 [`WindowCommand`] 落到 gpui 回调上。
//!
//! 插件手里只有 [`flick_plugin_ui::SurfaceQueue`]（排命令）与协议层的
//! `SurfaceHost`；真正要「改窗口、导航、发通知」的回调全要 `&mut App`，而插件
//! 调用宿主时正处在自己的 `render` 里，视图实体被借用着——所以命令先排队，等
//! 视图渲染结束、拿得到 `&mut App` 了再统一执行。
//!
//! 本模块只提供两样东西：
//! - [`NativeSurfaceHost`]：宿主那边「怎么执行一条命令」的回调表。
//! - [`DeferredHost`]：插件手里的出口，把协议调用翻译成 [`WindowCommand`] 排进
//!   [`CommandQueue`]。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};
use flick_plugin_ui::window::{CommandQueue, FooterSlotKind, SurfaceQueue, WindowCommand};
use gpui_kit::App;

/// 宿主执行一条命令的回调。
///
/// 这是 `&mut App` 出现的最外层：插件永远拿不到它，只有视图在渲染结束后用。
pub type ExecutorFn = Rc<dyn Fn(&mut App, WindowCommand)>;

/// 底栏单格写回的回调。
pub type FooterSlotFn = Rc<dyn Fn(&mut App, Option<FooterSlot>)>;

/// 原生 Surface 访问宿主的最小出口：一组「怎么执行」的回调。
///
/// 回调签名都带 `&mut App`，所以**不能**在插件 `render` 期间直接执行——调用方
/// 先把命令排进 [`CommandQueue`]，等视图不再被借用再交给这里的 [`Self::exec`]。
#[derive(Clone)]
pub struct NativeSurfaceHost {
    /// 请求宿主关闭当前 Surface（走现有 Surface 关闭流程）。
    pub close: Rc<dyn Fn(&mut App)>,
    /// 导航到另一个 Surface：`(cx, plugin_id, surface_id, params)`。
    ///
    /// `plugin_id` 为目标 Surface 所属插件 id（必填），宿主按
    /// `(plugin_id, surface_id)` 精确解析。
    pub navigate: Rc<dyn Fn(&mut App, &str, &str, BTreeMap<String, String>)>,
    /// 返回上一级。
    pub back: Rc<dyn Fn(&mut App)>,
    /// 按自身内容请求窗口位置与尺寸：`(cx, 位置, 尺寸)`，单位逻辑像素。
    ///
    /// 两个参数都是 `Option`，`None` 表示「这一项沿用默认值」：
    /// - 位置 `Some((x, y))`：相对面板窗口左上角的坐标。
    /// - 尺寸 `Some((宽, 高))`：窗口（独立窗形态）或面板卡片（内嵌形态）的大小。
    ///
    /// 内嵌形态两者都生效；独立窗口形态只能改窗口大小——Wayland 下客户端无法
    /// 设定 toplevel 绝对坐标，位置请求会被忽略（合成器决定窗口落在哪块屏）。
    /// 宿主按下限 [`flick_domain::SURFACE_MIN_SIDE`] 与当前屏幕夹取，因此插件
    /// 给出多大的值都不会产生不可用或超出屏幕的窗口。
    ///
    /// 只在**内容几何变化时**调用（例如布局完成后比较新旧值），宿主也会做
    /// 「值没变就早退」的保护；不要在 `render` 里无条件调用，重复请求会引发
    /// 无意义的窗口重排。
    ///  host.resize 的调用时机有两种：插件可以在 create 里立即调（探针就是这么做的），
    /// 也可以在自身 render 里调。这两种时机宿主都处在「借用中」：
    //
    //  - 独立窗：DetachedSurfaceView::new / render 都跑在窗口的 update 栈里。
    // cx.update_window(handle, …) 最终走 App::update_window_erased（gpui-pre-0.3.14/src/app.rs:3361-3382）：
    //    cx.windows.get_mut(window_id).and_then(Option::take) —— 窗口已被取出在栈上，这里拿到 None，
    // 闭包根本不执行，最后 result.context("window not found")（:2460-2474）返回 Err。
    // let _ = 把它吞掉 → 插件请求了尺寸，窗口纹丝不动，且无任何报错。
    //  - 内嵌面板：weak.update(cx, …) 走 EntityMap::update，实体正被租用时会
    // double_lease_panic("update", …)（gpui-pre-0.3.14/src/app/entity_map.rs:192、:311-312，
    // 消息 cannot update {type} while it is already being updated）。那是 panic，不是静默失败。
    pub resize: Rc<dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>)>,
    /// 发一条桌面通知：`(cx, 正文)`。
    ///
    /// 宿主转交桌面通知服务（`org.freedesktop.Notifications`），不走面板内
    /// 提示条。通知中心不可用时只记日志，调用方无需处理失败。
    pub notice: Rc<dyn Fn(&mut App, &str)>,
    /// 运行期修改宿主搜索框的占位文字：`(cx, 占位文字)`。
    ///
    /// Surface 声明里的 `search_placeholder` 只在注册时确定；插件若要在运行
    /// 期跟随内容变化（例如切换了内部标签页），用这个回调。
    pub set_search_placeholder: Rc<dyn Fn(&mut App, &str)>,
    /// 改写宿主搜索框的文本：`(cx, 新文本)`。
    ///
    /// 用于插件把自身状态回填到搜索框（例如切换了文件类型，仍想保留原关键词）。
    /// 这次写入**不会**再回调插件（否则插件与搜索框会互相触发）。
    /// `needs_search=false` 的 Surface 没有搜索框，调用被忽略。
    pub set_search_text: Rc<dyn Fn(&mut App, &str)>,
    /// 写底栏左格（状态 / 结果）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 只有声明了 `NativeSurfaceMeta::footer = true` 的 Surface 才生效，
    /// 否则宿主丢弃这次写入。
    pub set_status: FooterSlotFn,
    /// 写底栏中格（信息）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 用 [`flick_plugin_protocol::FooterSlot::warning`] /
    /// [`flick_plugin_protocol::FooterSlot::error`] 决定染色，
    /// `info` 为默认色。其余同 [`Self::set_status`]。
    pub set_message: FooterSlotFn,
    /// 写底栏右格（快捷键 / 短帮助）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 该格渲染时忽略语气，恒用默认色。其余同 [`Self::set_status`]。
    pub set_hint: FooterSlotFn,
    /// 打开链接、跨插件跳转这类「有权限含义的调用」。
    pub call: Rc<dyn Fn(&mut App, HostCall)>,
}

impl NativeSurfaceHost {
    /// 全部回调都丢弃的宿主出口：给不关心宿主的测试与占位使用。
    pub fn noop() -> Self {
        Self {
            close: Rc::new(|_| {}),
            navigate: Rc::new(|_, _, _, _| {}),
            back: Rc::new(|_| {}),
            resize: Rc::new(|_, _, _| {}),
            notice: Rc::new(|_, _| {}),
            set_search_placeholder: Rc::new(|_, _| {}),
            set_search_text: Rc::new(|_, _| {}),
            set_status: Rc::new(|_, _| {}),
            set_message: Rc::new(|_, _| {}),
            set_hint: Rc::new(|_, _| {}),
            call: Rc::new(|_, _| {}),
        }
    }

    /// 执行一条命令。
    ///
    /// 这是「窗口框架」的 gpui 落地点：[`flick_plugin_ui::SurfaceExecutor`] 的
    /// 实现就是拿一份本结构去 `run`。搜索框那两条（占位文字 / 文本）没有对应的
    /// 命令——它们描述的是宿主搜索框，不是窗口，所以不经过队列。
    pub fn exec(&self, cx: &mut App, command: WindowCommand) {
        match command {
            WindowCommand::Close => (self.close)(cx),
            WindowCommand::Navigate {
                plugin_id,
                surface_id,
                params,
            } => (self.navigate)(cx, &plugin_id, &surface_id, params),
            WindowCommand::Back => (self.back)(cx),
            WindowCommand::Resize { position, size } => (self.resize)(cx, position, size),
            WindowCommand::Notice(text) => {
                if let Some(text) = text {
                    (self.notice)(cx, &text);
                }
            }
            WindowCommand::Footer { slot, value } => match slot {
                FooterSlotKind::Status => (self.set_status)(cx, value),
                FooterSlotKind::Message => (self.set_message)(cx, value),
                FooterSlotKind::Hint => (self.set_hint)(cx, value),
            },
            WindowCommand::Call(call) => (self.call)(cx, call),
        }
    }
}

/// 组装给插件的出口：插件排进 [`CommandQueue`]，本结构把协议调用翻译成命令。
pub struct DeferredHost {
    /// 回调版出口；从外部注入出口时它是空的。
    callbacks: NativeSurfaceHost,
    /// 外部出口：进程外插件就是它。
    host: Option<Rc<dyn SurfaceHost>>,
    /// 排队的地方。与视图共有同一份。
    queue: Rc<CommandQueue>,
}

impl std::fmt::Debug for DeferredHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredHost")
            .field("queued", &self.queue.len())
            .finish()
    }
}

impl DeferredHost {
    /// 用一份宿主回调构造。
    pub fn new(callbacks: NativeSurfaceHost) -> Self {
        Self {
            callbacks,
            host: None,
            queue: Rc::new(CommandQueue::new()),
        }
    }

    /// 用一份现成的出口构造（进程外插件走这条）。
    ///
    /// 此时没有回调可执行：调用照样排队，取走后由调用方交给自己的出口。
    pub fn with_host(host: Rc<dyn SurfaceHost>) -> Self {
        Self {
            callbacks: NativeSurfaceHost::noop(),
            host: Some(host),
            queue: Rc::new(CommandQueue::new()),
        }
    }

    /// 排进一份现成的队列（视图与出口共用同一份时用这条）。
    pub fn with_queue(callbacks: NativeSurfaceHost, queue: Rc<CommandQueue>) -> Self {
        Self {
            callbacks,
            host: None,
            queue,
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

    /// 取走全部排队命令；视图在渲染结束后逐条执行。
    pub fn take(&self) -> Vec<WindowCommand> {
        self.queue.take()
    }

    /// 宿主回调本体：执行时由视图持有 `&mut App`。
    pub fn callbacks(&self) -> &NativeSurfaceHost {
        &self.callbacks
    }

    /// 排命令用的队列（与插件手里那份是同一个 `Rc`）。
    pub fn queue(&self) -> Rc<CommandQueue> {
        Rc::clone(&self.queue)
    }
}

impl SurfaceHost for DeferredHost {
    fn close(&self) {
        self.queue.push(WindowCommand::Close);
    }

    fn navigate(&self, surface_id: &str, params: BTreeMap<String, String>) {
        // 协议不带宽的插件 id：语义是「当前插件的另一个 Surface」，目标插件由
        // 宿主按会话补全，可见地留空。
        self.queue.push(WindowCommand::Navigate {
            plugin_id: String::new(),
            surface_id: surface_id.to_string(),
            params,
        });
    }

    fn back(&self) {
        self.queue.push(WindowCommand::Back);
    }

    fn resize(&self, position: Option<(f32, f32)>, size: Option<(f32, f32)>) {
        // 协议的两个参数沿用旧回调的名字，实际语义是（位置，尺寸）。
        self.queue.push(WindowCommand::Resize { position, size });
    }

    fn notice(&self, text: Option<String>) {
        self.queue.push(WindowCommand::Notice(text));
    }

    fn set_status(&self, slot: Option<FooterSlot>) {
        self.queue.footer(FooterSlotKind::Status, slot);
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        self.queue.footer(FooterSlotKind::Message, slot);
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        self.queue.footer(FooterSlotKind::Hint, slot);
    }

    fn call(&self, call: HostCall) -> Result<(), String> {
        match call {
            // 这三种宿主能直接执行，排进队列即可。
            HostCall::OpenUrl { .. } | HostCall::Notify { .. } | HostCall::OpenSurface { .. } => {
                self.queue.push(WindowCommand::Call(call));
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
    use super::{DeferredHost, NativeSurfaceHost};
    use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};
    use flick_plugin_ui::window::{FooterSlotKind, WindowCommand};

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
                WindowCommand::Close,
                WindowCommand::Back,
                WindowCommand::Notice(Some("提示".into())),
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
            WindowCommand::Footer {
                slot: FooterSlotKind::Status,
                ..
            }
        ));
        assert!(matches!(
            calls[1],
            WindowCommand::Footer {
                slot: FooterSlotKind::Hint,
                ..
            }
        ));
    }

    #[test]
    fn host_calls_become_window_commands() {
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
        assert!(
            host.call(HostCall::PluginDataGet {
                plugin_id: "demo".into(),
                key: "k".into(),
            })
            .is_err(),
        );
        let calls = host.take();
        assert_eq!(calls.len(), 2);
        assert!(matches!(
            calls[0],
            WindowCommand::Call(HostCall::OpenUrl { .. })
        ));
        assert!(matches!(
            calls[1],
            WindowCommand::Call(HostCall::Notify { .. })
        ));
    }

    #[test]
    fn navigate_without_plugin_id_is_marked_empty() {
        let host = host();
        host.navigate("other.page", Default::default());
        let calls = host.take();
        assert!(matches!(
            &calls[0],
            WindowCommand::Navigate { plugin_id, surface_id, .. }
                if plugin_id.is_empty() && surface_id == "other.page"
        ));
    }

    /// 视图与出口共用的队列必须是同一个：插件排进去的，视图取得到。
    #[test]
    fn a_shared_queue_is_seen_by_both_sides() {
        let queue = std::rc::Rc::new(flick_plugin_ui::CommandQueue::new());
        let host = DeferredHost::with_queue(NativeSurfaceHost::noop(), queue.clone());
        host.close();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.take(), vec![WindowCommand::Close]);
        assert!(host.take().is_empty());
    }
}
