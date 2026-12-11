//! 把 [`PluginUi`] 接到宿主侧的既有组件上。
//!
//! 插件作者写的是 [`crate::PluginUi`]（一个纯 `render`），宿主拿到的却是
//! gpui 视图（内嵌搜索面板、独立窗口都按 `AnyView` 工作）。本模块负责这层翻译，
//! 并且**只在这一处**翻译——宿主不再为每个插件手写一遍 `Entity` 胶水。
//!
//! 分工：
//! - 命令类动作（关窗、导航、退栈、改尺寸、通知）交给宿主注入的
//!   [`CommandFn`]，因为只有宿主知道窗口在哪；
//! - 底栏三格、结果回填、数据存储就地完成，宿主每帧把它们读出来。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionError, ActionOutcome};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceFooter, SurfaceHost};
use gpui_kit::*;

use crate::{PluginUi, PluginUiContext};

/// 插件 → 宿主的命令类动作。
///
/// 覆盖「宿主必须立刻动手」的几项；写底栏、回填结果、数据存储在 [`LocalHost`]
/// 里就地完成，不绕宿主一圈。
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceCommand {
    /// 关闭当前 Surface。
    Close,
    /// 导航到另一个 Surface；`plugin_id` 为空表示「当前插件的另一个 Surface」。
    Navigate {
        plugin_id: String,
        surface_id: String,
        params: BTreeMap<String, String>,
    },
    /// 返回上一级（来源 Surface）。
    Back,
    /// 按内容请求窗口尺寸，`None` 表示该项沿用默认。
    Resize {
        min: Option<(f32, f32)>,
        max: Option<(f32, f32)>,
    },
    /// 在宿主面板里显示一条提示。
    Notice(Option<String>),
    /// 用系统默认程序打开链接（`call(HostCall::OpenUrl)`）。
    OpenUrl(String),
    /// 发桌面通知（`call(HostCall::Notify)`）。
    DesktopNotify { title: String, body: String },
}

/// 宿主注入的命令回调：`(cx, 命令)`。
///
/// 用 `Rc<dyn Fn>` 而不是 `Send + Sync` 的 trait：命令最终都落到 gpui 的窗口
/// 实体上，只在 UI 线程执行。进程外插件的同一组命令改走 IPC 送到宿主，
/// 宿主侧再调用同一个回调——信号一样，只是多一跳序列化。
pub type CommandFn = Rc<dyn Fn(&mut App, SurfaceCommand)>;

/// 插件手里那份 [`SurfaceHost`]：命令排队等宿主取，其余就地完成。
///
/// 命令**排队**而不是立即回调：插件往往在自身 `render` 里请求关窗或改尺寸，
/// 此刻宿主视图正被借用，直接回调会 panic 或静默失败。视图在 effect 里
/// `drain_commands` 再逐条交给宿主。
pub struct LocalHost {
    footer: Mutex<SurfaceFooter>,
    outcome: Mutex<Option<ActionOutcome>>,
    pending: Mutex<Vec<SurfaceCommand>>,
    data: Option<Arc<dyn PluginDataStore>>,
    /// 排队后有新命令时叫醒视图重绘（视图借此在 effect 里处理它们）。
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl LocalHost {
    /// 构造一份本地宿主；`data` 为插件私有存储（宿主注入，可为 `None`）。
    pub fn new(data: Option<Arc<dyn PluginDataStore>>) -> Self {
        Self {
            footer: Mutex::new(SurfaceFooter::default()),
            outcome: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            data,
            wake: Mutex::new(None),
        }
    }

    /// 装上唤醒回调：每次排进新命令后调用一次，让视图尽快跑 effect。
    pub fn on_queued<F: Fn() + Send + Sync + 'static>(&self, wake: F) {
        *lock(&self.wake) = Some(Arc::new(wake));
    }

    /// 当前底栏三格；宿主每帧读一次用于渲染。
    pub fn footer(&self) -> SurfaceFooter {
        lock(&self.footer).clone()
    }

    /// 取走排队的命令；视图在 effect 里逐条交给宿主。
    pub fn drain_commands(&self) -> Vec<SurfaceCommand> {
        std::mem::take(&mut *lock(&self.pending))
    }

    fn send(&self, command: SurfaceCommand) {
        lock(&self.pending).push(command);
        let wake = lock(&self.wake).clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

impl SurfaceHost for LocalHost {
    fn close(&self) {
        self.send(SurfaceCommand::Close);
    }

    fn navigate(&self, surface_id: &str, params: BTreeMap<String, String>) {
        // 协议签名不带 plugin_id：语义是「当前插件的另一个 Surface 之间切换」，
        // 插件 id 由宿主会话补全，这里留空串作标记。
        self.send(SurfaceCommand::Navigate {
            plugin_id: String::new(),
            surface_id: surface_id.to_string(),
            params,
        });
    }

    fn back(&self) {
        self.send(SurfaceCommand::Back);
    }

    fn resize(&self, min: Option<(f32, f32)>, max: Option<(f32, f32)>) {
        self.send(SurfaceCommand::Resize { min, max });
    }

    fn notice(&self, text: Option<String>) {
        self.send(SurfaceCommand::Notice(text));
    }

    fn set_status(&self, slot: Option<FooterSlot>) {
        lock(&self.footer).status = slot;
    }

    fn set_message(&self, slot: Option<FooterSlot>) {
        lock(&self.footer).message = slot;
    }

    fn set_hint(&self, slot: Option<FooterSlot>) {
        lock(&self.footer).hint = slot;
    }

    fn call(&self, call: HostCall) -> Result<(), String> {
        match call {
            HostCall::OpenUrl { url } => {
                self.send(SurfaceCommand::OpenUrl(url));
                Ok(())
            }
            HostCall::Notify { title, body } => {
                self.send(SurfaceCommand::DesktopNotify { title, body });
                Ok(())
            }
            HostCall::OpenSurface {
                plugin_id,
                surface_id,
                params,
            } => {
                self.send(SurfaceCommand::Navigate {
                    plugin_id,
                    surface_id,
                    params,
                });
                Ok(())
            }
            // 读数据有同步契约（`data_store`），不走命令队列：队列是异步的，
            // 给不出返回值。宿主没注入存储时如实报错，别让插件误以为读到了空。
            HostCall::PluginDataGet { plugin_id, key } => {
                Err(format!("数据读取请走 data_store（{plugin_id}/{key}）"))
            }
        }
    }

    fn data_store(&self) -> Option<Arc<dyn PluginDataStore>> {
        self.data.clone()
    }

    fn deliver_outcome(&self, outcome: ActionOutcome) -> Result<(), ActionError> {
        *lock(&self.outcome) = Some(outcome);
        Ok(())
    }

    fn take_outcome(&self) -> Option<ActionOutcome> {
        lock(&self.outcome).take()
    }
}

/// 锁：底栏与命令队列只在 UI 线程碰，真争用不会发生；毒化时沿用内部值，
/// 免得一次 panic 让底栏从此写不进去。
fn lock<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 插件界面的宿主视图：实现 gpui 的 `Render`，宿主像普通视图一样挂它。
///
/// 每帧做三件事：取走回填结果 → 调插件 `render` → 在 effect 里把排队的命令
/// 交给宿主。命令一定在 `render` 之后处理，所以插件在这一帧里看到的状态
/// 是一致的。
pub struct PluginSurfaceView {
    ui: Arc<dyn PluginUi>,
    host: Arc<LocalHost>,
    command: CommandFn,
    query: String,
    focus: FocusHandle,
}

impl PluginSurfaceView {
    /// 构造宿主视图；`query` 为初始搜索文本。
    pub fn new(
        ui: Arc<dyn PluginUi>,
        host: Arc<LocalHost>,
        command: CommandFn,
        query: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            ui,
            host,
            command,
            query,
            focus: cx.focus_handle(),
        }
    }

    /// 宿主搜索框文本变化时调用；文本没变则不重绘。
    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.query == query {
            return;
        }
        self.query = query;
        cx.notify();
    }

    /// 插件侧有新状态时请求重绘。
    pub fn notify(&self, cx: &mut Context<Self>) {
        cx.notify();
    }
}

impl Render for PluginSurfaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 每帧取一次结果：`take_outcome` 取走即清空，插件不会重复看到同一条。
        let outcome = self.host.take_outcome();
        let host: Arc<dyn SurfaceHost> = self.host.clone();
        let mut ctx = PluginUiContext {
            host: &host,
            query: &self.query,
            outcome: outcome.as_ref(),
        };
        let body = self.ui.render(&mut ctx, cx);

        // 插件刚在 `render` 里可能排了关窗 / 改尺寸：推到 effect 里再交给宿主。
        let host = Arc::clone(&self.host);
        let run = self.command.clone();
        cx.defer(move |cx| {
            for command in host.drain_commands() {
                (run)(cx, command);
            }
        });

        div()
            .id("flick-plugin-surface-view")
            .size_full()
            .track_focus(&self.focus)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    // 不 `use super::*`：父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进来，
    // 让内置 `#[test]` 解析到它而递归爆栈（同 shell 的 `detached.rs`）。
    use super::LocalHost;
    use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceHost};
    use std::collections::BTreeMap;

    /// 底栏三格是本地状态：写进去什么就能读回什么，不需要宿主在场。
    #[test]
    fn footer_writes_are_local() {
        let host = LocalHost::new(None);
        host.set_status(Some(FooterSlot::info("5 个结果")));
        host.set_message(Some(FooterSlot::warning("慢一点")));
        host.set_hint(Some(FooterSlot::info("回车 打开")));
        let footer = host.footer();
        assert_eq!(
            footer.status.as_ref().map(|s| s.text.as_str()),
            Some("5 个结果")
        );
        assert_eq!(
            footer.hint.as_ref().map(|s| s.text.as_str()),
            Some("回车 打开")
        );
        assert!(!footer.is_empty());
    }

    /// 命令类动作只排队，等视图在 effect 里取走——插件常在自身 `render` 里调用，
    /// 此刻宿主正被借用，立刻回调会 reentrant panic。
    #[test]
    fn commands_queue_until_drained() {
        let host = LocalHost::new(None);
        host.close();
        host.back();
        host.resize(Some((400.0, 300.0)), None);
        host.navigate("ip", BTreeMap::new());
        host.notice(Some("提示".into()));

        let commands = host.drain_commands();
        assert_eq!(commands.len(), 5, "五次调用排成五条命令");
        assert!(matches!(commands[0], super::SurfaceCommand::Close));
        assert!(matches!(
            commands[4],
            super::SurfaceCommand::Notice(Some(_))
        ));
        assert!(host.drain_commands().is_empty(), "取走即清空，不会重复执行");
    }

    /// `call` 里能映射到命令的都排队；读数据这种要返回值的如实报错，
    /// 免得插件以为读到了空。
    #[test]
    fn host_calls_map_to_commands_or_fail_loudly() {
        let host = LocalHost::new(None);
        host.call(HostCall::OpenUrl {
            url: "https://example.com".into(),
        })
        .expect("打开链接可以排队");
        let commands = host.drain_commands();
        assert!(matches!(
            commands.as_slice(),
            [super::SurfaceCommand::OpenUrl(url)] if url == "https://example.com"
        ));

        let error = host
            .call(HostCall::PluginDataGet {
                plugin_id: "demo".into(),
                key: "k".into(),
            })
            .expect_err("同步读数据走不通命令队列");
        assert!(error.contains("data_store"), "错误里要指回正确的入口");
    }

    /// 没有存储时 `data_store` 返回 `None`，不为插件伪造一个空实现。
    #[test]
    fn data_store_is_absent_by_default() {
        let host = LocalHost::new(None);
        assert!(host.data_store().is_none());
    }
}
