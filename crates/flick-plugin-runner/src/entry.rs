//! 插件进程的入口：把「每个插件都要写一遍的那段 main」收到库里。
//!
//! 一个有界面的进程外插件，启动流程是固定的：解析 `--socket`、建视图注册表、
//! 向宿主自我介绍、起协议线程、起 gpui 主循环。其中**没有一行**与具体插件
//! 有关——变的只有三样东西：插件 id、注册哪些 Surface、提供哪些动作。把这段
//! 样板留在每个插件的 `main.rs` 里，结果是每个插件都在复述宿主协议的决定，
//! 而且必须复述得一模一样（少发一次 `Hello` 就整个连不上）。
//!
//! 所以入口做成两层：
//!
//! - [`run`]：三样东西塞进 [`Plugin`]，一行启动。绝大多数插件用这个。
//! - [`prepare`] + [`Prepared::run_gpui`]：想在自己初始化与开窗之间插一手
//!   （建连接池、读配置、预热缓存）的插件用这个。`run` 就是两者的组合。
//!
//! 两层都不能返回：gpui 的主循环一进去就不出来，而且「开着窗口却退出了主
//! 循环」在插件进程里没有意义。

use std::sync::Arc;

use flick_plugin::ActionSpec;
use flick_plugin_ipc::{HostMessage, PluginMessage};
use flick_plugin_ui::NativeSurfaceRegistry;

use crate::runner::PluginRunner;
use crate::ui_loop::{OpenRequest, UiLoop, WindowRequest};
use crate::window::{UiBridge, socket_from_args, spawn_transport_greeting};

/// 一个进程外插件的「我是谁」。
///
/// 三个字段就是各插件之间全部的差异：其余启动步骤由本模块按宿主协议完成。
pub struct Plugin {
    /// 插件 id，必须与清单里的一致——宿主按它认人。
    pub id: &'static str,
    /// 往注册表里填自己的 Surface。
    ///
    /// 传函数而不是注册表实例，是因为注册表不能复制、而主线程与协议线程要
    /// 各持一份语义上等价的：这里负责「怎么填」，填进哪一份由入口决定。
    pub surfaces: fn(&mut NativeSurfaceRegistry),
    /// 本插件提供的动作；宿主经 IPC 送来时在这一侧执行。
    pub actions: fn() -> Vec<ActionSpec>,
}

/// 起好的插件进程，只差 gpui 主循环。
///
/// [`prepare`] 把「连上、自我介绍、协议线程」都做完后才交出来，所以拿到它就
/// 意味着宿主已经认下了这个进程，可以放心做自己的初始化。
pub struct Prepared {
    plugin_id: &'static str,
    surfaces: Arc<NativeSurfaceRegistry>,
    outgoing: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
    windows_rx: std::sync::mpsc::Receiver<WindowRequest>,
}

impl Prepared {
    /// 进 gpui 主循环开窗，直到进程被要求退出。
    ///
    /// gpui 的主循环自己不返回；真回来了说明应用在收尾，这时插件进程也没有
    /// 继续存在的理由，直接退出，免得留下一个连得上却不再开窗的僵尸。
    pub fn run_gpui(self) {
        let mut ui_loop = UiLoop::new(
            self.plugin_id.to_string(),
            self.surfaces,
            self.outgoing,
        );
        let windows_rx = self.windows_rx;
        gpui_kit::application()
            .with_quit_mode(gpui_kit::QuitMode::Explicit)
            .run(move |cx: &mut gpui_kit::App| {
                // gpui-kit 的组件主题是全局状态，开窗之前必须先建起来——
                // 少了它，窗口里的任何一个组件都会在 `Theme::global` 上 panic。
                // 宿主在自己的启动流程里做同一件事。
                gpui_kit::init(cx);
                cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
                    loop {
                        // 轮询而不是阻塞等：协议线程在 tokio 上，主线程在 gpui
                        // 上，两边只靠这条 `std::sync::mpsc` 说话。20ms 对
                        // 「开窗要跟手」够用，又不会把主线程烧满。
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(20))
                            .await;
                        // `update` 在应用收尾时什么也不做；下一轮 timer 会把
                        // 任务一起取消，这里不必自己判断。
                        cx.update(|cx: &mut gpui_kit::App| {
                            while let Ok(request) = windows_rx.try_recv() {
                                ui_loop.apply_here(request, cx);
                            }
                        });
                    }
                })
                .detach();
            });
        std::process::exit(0);
    }
}

/// 启动一个进程外插件：连宿主、自我介绍、起协议线程，然后进 gpui 主循环。
///
/// 不返回。启动失败直接以非零码退出，并在 stderr 上说明原因——插件进程没人
/// 看得见它的退出码之外的信号，静默失败只会让宿主那边显示成「首帧读不出来」。
pub fn run(plugin: Plugin) -> ! {
    let id = plugin.id;
    match prepare(plugin) {
        Ok(prepared) => {
            prepared.run_gpui();
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("{id} 无法启动：{error}");
            std::process::exit(2);
        }
    }
}

/// 启动的前半段：连宿主、自我介绍、起协议线程。
///
/// 返回后宿主已经认下这个进程，开窗消息随时会到；调用方可以做自己的初始化，
/// 然后在准备好的时候进 [`Prepared::run_gpui`]。
pub fn prepare(plugin: Plugin) -> Result<Prepared, flick_plugin_ipc::WireError> {
    let socket = socket_from_args(std::env::args().skip(1))?;

    // 视图工厂只注册在本进程的注册表里：宿主那边只有元数据。自我介绍要带上
    // 它——宿主靠这份清单把 `<插件>/<Surface>` 解析成可打开的条目，空表等于
    // 「这个插件什么也没有」。
    let mut registry = NativeSurfaceRegistry::new();
    (plugin.surfaces)(&mut registry);
    let greeting = greeting_of(plugin.id, &registry);

    // 连接由传输线程自己建并驱动（见 `spawn_transport_greeting` 的说明），
    // `Hello` 也由它作为第一帧写出去，早于任何 `OpenWindow` 到达。
    let bridge = spawn_transport_greeting(socket, Some(greeting));
    let (windows_tx, windows_rx) = std::sync::mpsc::channel::<WindowRequest>();
    let outgoing = start_protocol(plugin.id, plugin.actions, bridge, windows_tx);

    // 主线程与协议线程共用同一份注册表：视图由主线程建，命令由协议线程发。
    Ok(Prepared {
        plugin_id: plugin.id,
        surfaces: Arc::new(registry),
        outgoing,
        windows_rx,
    })
}

/// 自我介绍帧：说自己是谁、有哪些 Surface。
///
/// 独立成函数是为了能在不开窗口、不起线程的测试里验证它的内容。
pub fn greeting_of(plugin_id: &str, registry: &NativeSurfaceRegistry) -> PluginMessage {
    let surfaces = registry
        .metas()
        .into_iter()
        .map(|(owner, surface_id, meta)| {
            debug_assert_eq!(owner, plugin_id, "注册表里混进了别的插件");
            (surface_id, meta)
        })
        .collect();
    PluginMessage::Hello {
        plugin_id: plugin_id.to_string(),
        surfaces,
    }
}

/// 起协议线程，返回视图回话用的出口。
///
/// `PluginRunner` 自己没有收帧循环——`handle` 是逐条处理的，得有人在前面喂
/// 它；这条线程就是喂饭的人。开窗指令顺手转给 UI 线程，窗口只能在那边建。
fn start_protocol(
    plugin_id: &'static str,
    actions: fn() -> Vec<ActionSpec>,
    bridge: UiBridge,
    windows: std::sync::mpsc::Sender<WindowRequest>,
) -> tokio::sync::mpsc::UnboundedSender<PluginMessage> {
    let (outgoing_tx, mut outgoing_rx) = tokio::sync::mpsc::unbounded_channel::<PluginMessage>();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("{plugin_id} 起协议线程失败：{error}");
                return;
            }
        };
        runtime.block_on(async move {
            let UiBridge {
                outgoing,
                mut incoming,
            } = bridge;
            let mut runner = PluginRunner::from_outgoing(
                outgoing,
                plugin_id.to_string(),
                // 协议线程不画窗口：注册表只被主线程用，清单已在开跑前发过。
                NativeSurfaceRegistry::new(),
            )
            .with_actions(actions());
            loop {
                tokio::select! {
                    message = incoming.recv() => {
                        let Some(message) = message else { break };
                        if matches!(message, HostMessage::Shutdown(())) {
                            break;
                        }
                        if let Some(request) = open_request(&message)
                            && windows.send(request).is_err()
                        {
                            break;
                        }
                        match runner.handle(message).await {
                            Ok(true) => {}
                            Ok(false) | Err(_) => break,
                        }
                    }
                    message = outgoing_rx.recv() => {
                        let Some(message) = message else { break };
                        if runner.send(message).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    });
    outgoing_tx
}

/// 开窗 / 关窗两条消息转成 UI 线程的指令；别的消息 UI 侧不用管。
fn open_request(message: &HostMessage) -> Option<WindowRequest> {
    match message {
        msg @ HostMessage::OpenWindow { .. } => {
            OpenRequest::from_message(msg).map(WindowRequest::Open)
        }
        HostMessage::CloseWindow { session_id } => Some(WindowRequest::Close(*session_id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{NativeSurfaceMeta, SurfaceKind, SurfacePlacement};
    use std::sync::Arc;

    // 纯层对任何 `T: Any + Send + Sync` 都有 blanket impl，不必手写。
    struct NoopFactory;

    fn meta(title: &str) -> NativeSurfaceMeta {
        NativeSurfaceMeta {
            title: title.into(),
            kind: SurfaceKind::Panel,
            placement: SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: false,
        }
    }

    fn register_demo(registry: &mut NativeSurfaceRegistry) {
        registry.register("demo", "page", meta("示例"), Arc::new(NoopFactory));
    }

    /// 自我介绍要带上本插件声明的 Surface，且不能混进别人的。
    #[test]
    fn greeting_carries_the_declared_surfaces() {
        let mut registry = NativeSurfaceRegistry::new();
        register_demo(&mut registry);

        match greeting_of("demo", &registry) {
            PluginMessage::Hello {
                plugin_id,
                surfaces,
            } => {
                assert_eq!(plugin_id, "demo");
                assert_eq!(surfaces.len(), 1);
                assert_eq!(surfaces[0].0, "page");
                assert_eq!(surfaces[0].1.title, "示例");
            }
            other => panic!("应当是 Hello，实际是 {other:?}"),
        }
    }

    /// 什么都不注册也是合法的：清单为空，但握手照常进行。
    #[test]
    fn a_plugin_without_surfaces_still_greets() {
        let registry = NativeSurfaceRegistry::new();
        match greeting_of("demo", &registry) {
            PluginMessage::Hello { surfaces, .. } => assert!(surfaces.is_empty()),
            other => panic!("应当是 Hello，实际是 {other:?}"),
        }
    }

    /// 开窗与关窗要转给 UI 线程，其余消息 UI 侧不关心。
    #[test]
    fn only_window_messages_reach_the_ui_thread() {
        let shutdown = HostMessage::Shutdown(());
        assert!(open_request(&shutdown).is_none());

        let session = flick_domain::SurfaceSessionId::new();
        match open_request(&HostMessage::CloseWindow { session_id: session }) {
            Some(WindowRequest::Close(session_id)) => assert_eq!(session_id, session),
            _ => panic!("CloseWindow 应当转成 Close"),
        }
    }
}
