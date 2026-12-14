//! 插件进程里的窗口上下文与帧桥。
//!
//! gpui 主线程是同步的，`Connection` 的读写是 async 的，两者之间隔着一个无界
//! channel：UI 侧只管把帧塞进去，真正的写发生在后台线程。没有这一层，插件
//! 渲染时的每一条「关窗」「改尺寸」都得在主线程上阻塞等待。
//!
//! 这里**不碰 gpui 类型**，好让测试不需要窗口环境；画窗口的那部分在
//! [`crate::ui_loop`]。

use std::sync::Arc;

use flick_domain::SurfaceSessionId;
use flick_plugin_ipc::{HostMessage, PluginMessage, PluginRequest, WireError};
use flick_plugin_protocol::{HostCall, SurfaceHost};
use flick_plugin_protocol::SurfaceCommand;

use crate::{IpcSurfaceHost, PluginRunner};

/// 插件进程中的一个窗口。
///
/// 每个窗口对应宿主发来的一条 `OpenWindow`，共享同一条连接：帧里带着
/// `session_id`，宿主据此知道是哪扇窗在说话。
pub struct PluginWindowContext {
    session_id: SurfaceSessionId,
    host: Arc<dyn SurfaceHost>,
}

impl PluginWindowContext {
    /// 为一扇窗建上下文。
    pub fn new(
        session_id: SurfaceSessionId,
        tx: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
    ) -> Self {
        Self {
            session_id,
            host: Arc::new(IpcSurfaceHost::new(session_id, tx)),
        }
    }

    /// 窗口所属的宿主会话。
    pub fn session_id(&self) -> SurfaceSessionId {
        self.session_id
    }

    /// 本窗口的 `SurfaceHost`：插件渲染时用它推底栏、发调用。
    ///
    /// 同一个实例每帧都返回同一份——插件可能在多处长期持有它。
    pub fn host(&self) -> Arc<dyn SurfaceHost> {
        Arc::clone(&self.host)
    }
}

/// 把 UI 线程上产生的 [`SurfaceCommand`] 翻译成一帧发给宿主。
///
/// 这是进程内插件与进程外插件唯一的分岔口：进程内插件把命令直接交给宿主
/// 回调，进程外插件把它序列化后走 socket。翻译**只**发生在这里，于是宿主
/// 处理两种插件时面对的是同一组语义。
pub fn command_to_message(
    session_id: SurfaceSessionId,
    command: &SurfaceCommand,
) -> Option<PluginMessage> {
    let request = match command {
        SurfaceCommand::Close => PluginRequest::CloseWindow,
        SurfaceCommand::Navigate {
            plugin_id,
            surface_id,
            params,
        } => {
            // 空串是「本插件的另一个 Surface」（协议 `Navigate` 的语义）；
            // 非空则是跨插件跳转，只有宿主能裁决，必须走 `HostCall` 的审批
            // 通道，否则一次越权跳转会被当成普通导航静默放行。
            if plugin_id.is_empty() {
                PluginRequest::Navigate {
                    surface_id: surface_id.clone(),
                    params: params.clone(),
                }
            } else {
                PluginRequest::Call {
                    call: HostCall::OpenSurface {
                        plugin_id: plugin_id.clone(),
                        surface_id: surface_id.clone(),
                        params: params.clone(),
                    },
                }
            }
        }
        SurfaceCommand::Back => PluginRequest::Back,
        SurfaceCommand::Resize { min, max } => PluginRequest::Resize {
            min: *min,
            max: *max,
        },
        SurfaceCommand::Notice(text) => PluginRequest::Notice { text: text.clone() },
        SurfaceCommand::OpenUrl(url) => PluginRequest::Call {
            call: HostCall::OpenUrl { url: url.clone() },
        },
        SurfaceCommand::DesktopNotify { title, body } => PluginRequest::Call {
            call: HostCall::Notify {
                title: title.clone(),
                body: body.clone(),
            },
        },
    };
    Some(PluginMessage::Request {
        session_id,
        request,
    })
}

/// 事件循环的桥。
///
/// 两个方向各自一个 channel：收帧由后台线程写入、UI 线程读；发帧由 UI 线程
/// 写、后台线程读。任一侧阻塞都不会拖住另一侧。
pub struct UiBridge {
    /// 插件 → 宿主：UI 线程把帧塞进来，后台线程负责写出。
    pub outgoing: tokio::sync::mpsc::UnboundedSender<PluginMessage>,
    /// 宿主 → 插件：后台线程读到的帧，UI 线程从这里取。
    pub incoming: tokio::sync::mpsc::UnboundedReceiver<HostMessage>,
}

/// 插件进程的入口：连回宿主，然后跑收发循环直到被要求退出。
///
/// 宿主拉起插件进程时就按这个约定传参——`--socket <path>`。缺参数要报错而
/// 不是静默退出：从终端手动跑它的人得知道哪儿错了。
pub async fn serve(
    plugin_id: String,
    surfaces: flick_plugin_ui::NativeSurfaceRegistry,
) -> Result<(), WireError> {
    let socket = socket_from_args(std::env::args().skip(1))?;
    let mut runner = PluginRunner::start(&socket, plugin_id, surfaces).await?;
    runner.run().await
}

/// 从命令行参数里取 `--socket <path>`。
pub fn socket_from_args(
    args: impl IntoIterator<Item = String>,
) -> Result<std::path::PathBuf, WireError> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--socket" {
            return match args.next() {
                // 下一个是 flag 说明值没给：`Ok("--verbose")` 会让后面的
                // 连接报一个与真实原因毫无关系的 io 错误。
                Some(value) if value.starts_with('-') => Err(WireError::Rejected(format!(
                    "--socket 后面缺路径，实际是 {value}"
                ))),
                Some(path) => Ok(path.into()),
                None => Err(WireError::Rejected("--socket 后面缺路径".into())),
            };
        }
    }
    Err(WireError::Rejected(
        "缺少 --socket 参数：插件进程只能由宿主拉起".into(),
    ))
}

/// 启动后台收发线程，返回 UI 线程要读的桥。
///
/// `connection` 的所有权交给后台线程：gpui 主线程不做网络读写。
pub fn spawn_transport(connection: flick_plugin_ipc::Connection) -> UiBridge {
    let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<PluginMessage>();
    let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel::<HostMessage>();
    spawn_with(move || async move { Ok(connection) }, None, out_rx, in_tx);
    UiBridge {
        outgoing: out_tx,
        incoming: in_rx,
    }
}

/// 同 [`spawn_transport`]，但连到 `socket` 并把 `greeting` 作为**第一帧**写出去。
///
/// 宿主把首帧 `Hello` 当握手：不发就不认得这个进程。把发送放在这条线程而不是
/// 交给调用方「记得先发」——调用方的收帧循环什么时候起、在哪个线程起都不受
/// 控制，漏一次就是整个插件连不上。
///
/// **连接由这条线程自己建**，不是在外面建好递进来：`UnixStream` 的读写要靠
/// 建它的那个 runtime 的 reactor 驱动，用临时 runtime 连完就 drop，之后每一次
/// 读写都会报「A Tokio 1.x context was found, but it is being shutdown」，
/// 表现成「插件连上了却不说话」。
pub fn spawn_transport_greeting(
    socket: impl AsRef<std::path::Path> + Send + 'static,
    greeting: Option<PluginMessage>,
) -> UiBridge {
    let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<PluginMessage>();
    let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel::<HostMessage>();
    spawn_with(
        move || async move { flick_plugin_ipc::Connection::connect(socket.as_ref()).await },
        greeting,
        out_rx,
        in_tx,
    );
    UiBridge {
        outgoing: out_tx,
        incoming: in_rx,
    }
}

/// 两条入口共用的内核：开线程、建 runtime、拿到连接、发问候、进收发循环。
///
/// `connect` 在后台线程自己的 runtime 里被 await，这样连接从诞生起就归这个
/// runtime 驱动，不会出现「建它的 runtime 已经关了」。
fn spawn_with<C, F>(
    connect: C,
    greeting: Option<PluginMessage>,
    mut out_rx: tokio::sync::mpsc::UnboundedReceiver<PluginMessage>,
    in_tx: tokio::sync::mpsc::UnboundedSender<HostMessage>,
) where
    C: FnOnce() -> F + Send + 'static,
    F: std::future::Future<Output = Result<flick_plugin_ipc::Connection, WireError>>,
{
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                tracing::error!(%error, "插件进程建 tokio 运行时失败");
                return;
            }
        };
        runtime.block_on(async move {
            let mut connection = match connect().await {
                Ok(connection) => connection,
                Err(error) => {
                    // 必须在 stderr 上留下痕迹：连不上时宿主只会看到
                    // 「首帧读不出来」，真正的原因（socket 路径错了、宿主没起）
                    // 只有这里说得出。
                    eprintln!("插件连宿主失败：{error}");
                    return;
                }
            };
            // 先自我介绍，再进循环：宿主那边可能已经卡在等首帧了。
            if let Some(greeting) = greeting
                && let Err(error) = connection.write_plugin(&greeting).await
            {
                // 用 `eprintln!` 而不是 `tracing::error!`：插件默认没有装
                // subscriber，这条错误一旦只走 tracing 就彻底静默，宿主那边
                // 只能看到一个「首帧读不出来」，根因全丢。
                eprintln!("写 Hello 失败：{error}");
                return;
            }
            loop {
                // `biased` 是必须的，不是优化：UI 侧 drop 掉 sender 时，
                // 读分支可能恰好也是 Ready（宿主刚写完最后一帧）。随机轮询
                // 会让「退出」和「再读一帧」这两件事五五开，测试因此偶发。
                tokio::select! {
                    // `biased`：UI 侧 drop 掉 sender 后立刻收尾，不与读分支
                    // 抢同一轮的调度顺序（默认随机，测试会偶发）。
                    biased;
                    outgoing = out_rx.recv() => match outgoing {
                        Some(message) => {
                            if let Err(error) = connection.write_plugin(&message).await {
                                tracing::debug!(%error, "写宿主失败");
                                break;
                            }
                        }
                        // UI 侧已关（窗口都关了）：没有话要说了。
                        None => break,
                    },
                    incoming = connection.read_host() => match incoming {
                        Ok(message) => {
                            // 对端已经关了全部窗口，再塞也没人接。
                            if in_tx.send(message).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            tracing::debug!(%error, "插件连接结束");
                            break;
                        }
                    },
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use flick_plugin_ipc::Connection;
    use tokio::net::UnixStream;

    fn session() -> SurfaceSessionId {
        SurfaceSessionId::new()
    }

    /// 关窗带上本窗口的会话 id——宿主靠它区分是哪扇窗要关。
    #[test]
    fn close_carries_the_window_session() {
        let id = session();
        let message = command_to_message(id, &SurfaceCommand::Close).expect("关窗该产生一帧");
        match message {
            PluginMessage::Request {
                session_id,
                request,
            } => {
                assert_eq!(session_id, id, "帧上要带本窗口的会话");
                assert_eq!(request, PluginRequest::CloseWindow);
            }
            other => panic!("意外的帧：{other:?}"),
        }
    }

    /// 导航保留目标与参数；`plugin_id` 不进线协议（插件只在自己的 Surface
    /// 之间走）。
    #[test]
    fn navigate_keeps_target_and_params() {
        let command = SurfaceCommand::Navigate {
            plugin_id: String::new(),
            surface_id: "detail".into(),
            params: BTreeMap::from([("q".to_string(), "你好".to_string())]),
        };
        match command_to_message(session(), &command).expect("该产生一帧") {
            PluginMessage::Request {
                request: PluginRequest::Navigate { surface_id, params },
                ..
            } => {
                assert_eq!(surface_id, "detail");
                assert_eq!(params.get("q").map(String::as_str), Some("你好"));
            }
            other => panic!("意外的帧：{other:?}"),
        }
    }

    /// 「撤掉提示」在协议里就是 `text: None`，两种情形都该发出一帧。
    #[test]
    fn clearing_a_notice_is_an_empty_notice() {
        for (command, expected) in [
            (SurfaceCommand::Notice(None), None),
            (SurfaceCommand::Notice(Some("有".into())), Some("有")),
        ] {
            match command_to_message(session(), &command).expect("该产生一帧") {
                PluginMessage::Request {
                    request: PluginRequest::Notice { text },
                    ..
                } => assert_eq!(text.as_deref(), expected),
                other => panic!("意外的帧：{other:?}"),
            }
        }
    }

    /// 需要权限校验的宿主调用走 `Call`，与窗口控制分开。
    #[test]
    fn permissioned_actions_become_host_calls() {
        match command_to_message(
            session(),
            &SurfaceCommand::DesktopNotify {
                title: "标题".into(),
                body: "正文".into(),
            },
        )
        .expect("该产生一帧")
        {
            PluginMessage::Request {
                request:
                    PluginRequest::Call {
                        call: HostCall::Notify { title, body },
                    },
                ..
            } => {
                assert_eq!(title, "标题");
                assert_eq!(body, "正文");
            }
            other => panic!("意外的帧：{other:?}"),
        }
    }

    /// 桥两个方向都要通：宿主发来的帧能读到，插件发出去的帧能写到宿主。
    #[tokio::test]
    async fn bridge_forwards_both_directions() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let mut bridge = spawn_transport(Connection::from_stream(plugin_stream));
        host.write_host(&HostMessage::Welcome {
            host_version: "t".into(),
        })
        .await
        .expect("宿主写");
        match bridge.incoming.recv().await.expect("桥应转发") {
            HostMessage::Welcome { host_version } => assert_eq!(host_version, "t"),
            other => panic!("意外的消息：{other:?}"),
        }
        bridge
            .outgoing
            .send(PluginMessage::Invalidate(()))
            .expect("插件发");
        assert!(matches!(
            host.read_plugin().await.expect("宿主读"),
            PluginMessage::Invalidate(())
        ));
    }

    /// 自我介绍必须是宿主读到的**第一帧**。
    ///
    /// 宿主拿首帧 `Hello` 当握手：顺序错了（哪怕后面补发）就等于没连上。
    #[tokio::test]
    async fn greeting_is_the_first_frame_on_the_wire() {
        // 传输线程自己连：连接归它的 runtime 驱动，测试这边只管 accept。
        let dir = std::env::temp_dir().join(format!("flick-greeting-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建目录");
        let socket = dir.join("plugin.sock");
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let accept = tokio::spawn(async move {
            let listener = tokio::net::UnixListener::bind(&socket).expect("监听");
            ready_tx.send(socket).expect("交路径");
            listener.accept().await.expect("收连接").0
        });
        let socket = ready_rx.await.expect("拿路径");
        let greeting = PluginMessage::Hello {
            plugin_id: "demo".into(),
            surfaces: Vec::new(),
        };
        let bridge = spawn_transport_greeting(socket, Some(greeting));
        let mut host = Connection::from_stream(accept.await.expect("accept"));
        // 桥一上来就该把 Hello 写出去，不必等调用方先发点什么。
        match host.read_plugin().await.expect("宿主读首帧") {
            PluginMessage::Hello { plugin_id, .. } => assert_eq!(plugin_id, "demo"),
            other => panic!("首帧应当是 Hello，实际是 {other:?}"),
        }
        // 之后照常收发。
        bridge
            .outgoing
            .send(PluginMessage::Invalidate(()))
            .expect("插件发");
        assert!(matches!(
            host.read_plugin().await.expect("宿主读"),
            PluginMessage::Invalidate(())
        ));
    }

    /// 不给问候语时桥上不多发任何东西（原来的行为不变）。
    #[tokio::test]
    async fn no_greeting_means_no_frame() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let bridge = spawn_transport(Connection::from_stream(plugin_stream));
        bridge
            .outgoing
            .send(PluginMessage::Invalidate(()))
            .expect("插件发");
        assert!(matches!(
            host.read_plugin().await.expect("宿主读"),
            PluginMessage::Invalidate(())
        ));
    }

    /// 窗口上下文的宿主把底栏写在本地、把命令塞进发送端：两件事都不该碰
    /// 网络，UI 线程上才是安全的。
    #[test]
    fn window_host_sends_frames_without_blocking() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let id = session();
        let window = PluginWindowContext::new(id, tx);
        window
            .host()
            .set_status(Some(flick_plugin_protocol::FooterSlot::info("3 个")));
        // 底栏仍由 `IpcSurfaceHost` 走 `PluginMessage::Footer`：进程外插件的底栏
        // 是宿主渲染的，绕不开 socket。
        assert!(rx.try_recv().is_ok(), "底栏应作为一帧发出");

        window.host().close();
        assert!(matches!(
            rx.try_recv(),
            Ok(PluginMessage::Request {
                request: PluginRequest::CloseWindow,
                ..
            })
        ));
    }

    /// 宿主按 `--socket <path>` 拉起插件；参数可以在任意位置。
    #[test]
    fn socket_argument_is_found_anywhere() {
        let parsed = socket_from_args(
            ["--verbose", "--socket", "/run/x.sock", "--other"]
                .into_iter()
                .map(String::from),
        )
        .expect("应当解析出来");
        assert_eq!(parsed, std::path::PathBuf::from("/run/x.sock"));
    }

    /// 手动运行插件进程时最常见的两种错法：忘参数、参数缺值。
    #[test]
    fn a_missing_socket_argument_is_an_error() {
        assert!(matches!(
            socket_from_args(std::iter::empty()),
            Err(WireError::Rejected(_))
        ));
        assert!(matches!(
            socket_from_args(["--socket".to_string()].into_iter()),
            Err(WireError::Rejected(_))
        ));
    }

    /// UI 侧把桥丢掉（所有窗口都关了）之后，后台线程必须退出并关掉连接：
    /// 宿主那边要能读到 `Closed`，而不是对着一条半死的 socket 空等。
    #[tokio::test]
    async fn dropping_the_bridge_closes_the_connection() {
        let (host_stream, plugin_stream) = UnixStream::pair().expect("建 socket 对");
        let mut host = Connection::from_stream(host_stream);
        let bridge = spawn_transport(Connection::from_stream(plugin_stream));
        drop(bridge);

        // 宿主写一帧：后台线程已退出，写可能成功（缓冲）也可能失败，都不重要。
        let _ = host
            .write_host(&HostMessage::Welcome {
                host_version: "x".into(),
            })
            .await;
        // 关键是读得到结束，且不被拖住。
        match tokio::time::timeout(std::time::Duration::from_secs(5), host.read_plugin()).await {
            Ok(Err(WireError::Closed)) => {}
            Ok(other) => panic!("期望读到连接结束，实际：{other:?}"),
            Err(_elapsed) => panic!("5 秒内没等到连接关闭"),
        }
    }

    /// 跨插件跳转不能走 `Navigate`：那个报文语义是「本插件的另一个
    /// Surface」，宿主不会再做权限校验。
    #[test]
    fn cross_plugin_navigation_goes_through_host_call() {
        let command = SurfaceCommand::Navigate {
            plugin_id: "other.plugin".into(),
            surface_id: "page".into(),
            params: BTreeMap::new(),
        };
        match command_to_message(session(), &command).expect("该产生一帧") {
            PluginMessage::Request {
                request:
                    PluginRequest::Call {
                        call: HostCall::OpenSurface { plugin_id, .. },
                    },
                ..
            } => assert_eq!(plugin_id, "other.plugin"),
            other => panic!("跨插件跳转应走 HostCall，实际：{other:?}"),
        }
    }

    /// `--socket` 后面跟的是另一个 flag：值没给，要报错。
    #[test]
    fn socket_argument_does_not_swallow_a_flag() {
        assert!(matches!(
            socket_from_args(["--socket".to_string(), "--verbose".to_string()].into_iter()),
            Err(WireError::Rejected(_))
        ));
    }

    /// `Resize` 的两端都可能单独为空，映射要原样保留。
    #[test]
    fn resize_keeps_optional_edges() {
        let command = SurfaceCommand::Resize {
            min: None,
            max: Some((640.0, 480.0)),
        };
        match command_to_message(session(), &command).expect("该产生一帧") {
            PluginMessage::Request {
                request: PluginRequest::Resize { min, max },
                ..
            } => {
                assert_eq!(min, None);
                assert_eq!(max, Some((640.0, 480.0)));
            }
            other => panic!("意外的帧：{other:?}"),
        }
    }

    /// 打开链接是权限敏感操作，走 `Call` 而不是窗口控制。
    #[test]
    fn open_url_becomes_a_host_call() {
        match command_to_message(
            session(),
            &SurfaceCommand::OpenUrl("https://example.com".into()),
        )
        .expect("该产生一帧")
        {
            PluginMessage::Request {
                request:
                    PluginRequest::Call {
                        call: HostCall::OpenUrl { url },
                    },
                ..
            } => assert_eq!(url, "https://example.com"),
            other => panic!("意外的帧：{other:?}"),
        }
    }
}
