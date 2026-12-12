//! 用真实的子进程验证 supervisor 的启动、握手、消息往返与退出。
//!
//! 靶子是 `src/bin/fake-plugin.rs`——一个用同一个 crate 说话的迷你插件进程，
//! 由 cargo 编译成可执行文件，路径从 `CARGO_BIN_EXE_fake-plugin` 拿到。

use std::path::PathBuf;
use std::time::Duration;

use flick_domain::SurfaceSessionId;
use flick_plugin_ipc::{
    HostMessage, PluginRequest, PluginSupervisor, SpawnSpec, WireError, socket_path,
};

/// 假插件可执行文件，由 cargo 在编译测试时一并产出。
fn fake_plugin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_fake-plugin"))
}

fn spec(args: &[&str]) -> SpawnSpec {
    SpawnSpec {
        plugin_id: "demo".into(),
        command: fake_plugin(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env: Vec::new(),
    }
}

#[tokio::test]
async fn spawn_receives_hello_and_delivers_welcome() {
    let dir = tempfile::tempdir().expect("临时目录");
    let mut supervisor = PluginSupervisor::spawn(spec(&[]), dir.path())
        .await
        .expect("启动应成功");
    assert_eq!(supervisor.plugin_id(), "demo");
    // socket 文件确实建在了约定位置。
    assert!(socket_path(dir.path(), "demo").exists());

    // 假插件读到 `Welcome` 后会一直等到断开；发一条 `Shutdown` 让它自己退。
    let session = SurfaceSessionId::new();
    supervisor
        .send(&HostMessage::CloseWindow {
            session_id: session,
        })
        .await
        .expect("发送");
    assert!(supervisor.shutdown().await, "插件应在时限内自己退出");
}

#[tokio::test]
async fn a_plugin_reporting_another_id_is_rejected() {
    let dir = tempfile::tempdir().expect("临时目录");
    let error = match PluginSupervisor::spawn(spec(&["--report-as", "impostor"]), dir.path()).await
    {
        Ok(supervisor) => panic!("不该接受自报为别家的插件：{}", supervisor.plugin_id()),
        Err(error) => error,
    };
    match error {
        WireError::Rejected(reason) => assert!(
            reason.contains("impostor"),
            "拒绝原因该带上对方的自报 id：{reason}"
        ),
        other => panic!("期望 Rejected，实际：{other:?}"),
    }
    // 校验失败要顺手把 socket 清掉，否则下次启动被陈旧文件挡住。
    assert!(!socket_path(dir.path(), "demo").exists());
}

#[tokio::test]
async fn a_plugin_that_stays_silent_is_rejected() {
    let dir = tempfile::tempdir().expect("临时目录");
    let error = match PluginSupervisor::spawn(spec(&["--no-hello"]), dir.path()).await {
        Ok(supervisor) => panic!("不该接受一上来不说话的插件：{}", supervisor.plugin_id()),
        Err(error) => error,
    };
    // 连上又不说话，读首帧会挂到超时——这里断言的只是「报错而不是成功」。
    assert!(
        matches!(error, WireError::Rejected(_) | WireError::Io(_)),
        "实际：{error:?}"
    );
}

#[tokio::test]
async fn shutdown_kills_a_plugin_that_ignores_it() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(spec(&["--ignore-shutdown"]), dir.path())
        .await
        .expect("启动应成功");
    let started = std::time::Instant::now();
    assert!(!supervisor.shutdown().await, "赖着不走应报未优雅退出");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "强杀不该拖过超时：{:?}",
        started.elapsed()
    );
}

/// 一趟完整往返：宿主发 `Query`，假插件不处理但活到连接结束——这里只要
/// 确认往插件方向的帧不会因为握手顺序写反而卡住。
#[tokio::test]
async fn host_messages_reach_the_plugin() {
    let dir = tempfile::tempdir().expect("临时目录");
    let mut supervisor = PluginSupervisor::spawn(spec(&[]), dir.path())
        .await
        .expect("启动应成功");
    let session = SurfaceSessionId::new();
    supervisor
        .send(&HostMessage::Query {
            session_id: session,
            text: "hello".into(),
        })
        .await
        .expect("发送查询");
    // 插件不回话；再发一条 `Shutdown`，能读到进程退出就说明路上的帧没有把它
    // 的读循环搞崩。
    assert!(supervisor.shutdown().await);
}

/// 假插件一收到 `Shutdown` 就返回——确保 `recv` 之后连接关闭映射成 `Closed`，
/// 而不是一个会让宿主当故障上报的 io 错误。
#[tokio::test]
async fn plugin_exit_surfaces_as_closed() {
    let dir = tempfile::tempdir().expect("临时目录");
    let mut supervisor = PluginSupervisor::spawn(spec(&[]), dir.path())
        .await
        .expect("启动应成功");
    supervisor
        .send(&HostMessage::Shutdown(()))
        .await
        .expect("发送退出");
    match supervisor.recv().await {
        Err(WireError::Closed) => {}
        // 插件可能先把 in-flight 的东西发完；但这里它没有别的话要说。
        Ok(message) => panic!("插件不该主动发消息：{message:?}"),
        Err(other) => panic!("期望 Closed，实际：{other:?}"),
    }
}

/// 宿主请插件开窗后，插件回的窗口请求能经 `recv` 原样拿到。
///
/// 这条串的是「宿主 → 插件开窗 → 插件回话 → 宿主收帧」的整条链路，也是守护
/// 进程把 `Resize` 翻成 `HostToUi::SurfaceResized` 的输入。
#[tokio::test]
async fn a_plugin_answers_an_open_window_request() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(spec(&["--echo-open"]), dir.path())
        .await
        .expect("启动应成功");

    let session = SurfaceSessionId::new();
    let reply = supervisor
        .open_window(HostMessage::OpenWindow {
            session_id: session,
            needs_search: false,
            surface: "page".into(),
            params: Default::default(),
            theme: flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark),
            style: flick_plugin_protocol::SurfaceStyle::default(),
            window_controls: flick_domain::WindowControlStyle::default(),
            footer: false,
        })
        .await
        .expect("写请求");
    assert!(matches!(reply, flick_plugin_ipc::PluginWindowReply::Opened));

    let message = tokio::time::timeout(Duration::from_secs(2), supervisor.recv())
        .await
        .expect("插件应当在时限内回话")
        .expect("读回帧");
    match message {
        flick_plugin_ipc::PluginMessage::Request {
            session_id: got,
            request: PluginRequest::Resize { min, max },
        } => {
            assert_eq!(got, session);
            assert_eq!(min, Some((640.0, 480.0)));
            assert_eq!(max, Some((640.0, 480.0)));
        }
        other => panic!("期望尺寸请求，实际：{other:?}"),
    }
    assert!(supervisor.shutdown().await, "插件应在时限内自己退出");
}
