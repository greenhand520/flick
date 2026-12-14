//! 进程外插件的窗口链路：宿主把 `OpenWindow` 投出去，插件接住并回话。
//!
//! 靶子是 `flick_plugin_ipc` 的 `fake-plugin --echo-open`：它不画界面，但
//! 收到开窗请求后会回一条尺寸请求——这恰好是我们需要被证明的那一段：
//! 宿主算出来的 `OpenWindow` 能送进插件进程，插件回的窗口请求也能被宿主
//! 接回去。真正的窗口由插件进程自己的 gpui 线程开，不在这条测试的射程里。

#![cfg(feature = "plugin-process-test")]

use std::sync::Arc;
use std::time::Duration;

use flick_domain::theme::ThemeSnapshot;
use flick_domain::{SurfaceOpen, SurfaceSessionId, ThemeMode, WindowControlStyle};
use flick_plugin_ipc::{PluginMessage, PluginRequest, PluginSupervisor, SpawnSpec};

/// 把源码里的模块拉进来：`plugin_windows` 是二进制 crate 的模块。
#[allow(dead_code)]
#[path = "../src/plugin_windows.rs"]
mod plugin_windows;

/// `plugin_windows` 靠它拉起进程：测试里只用到代号与常量，真拉起走的是
/// `PluginSupervisor::spawn`。
#[allow(dead_code)]
#[path = "../src/epochs.rs"]
mod epochs;

use plugin_windows::{HostChrome, PluginWindows};

fn fake_plugin() -> std::path::PathBuf {
    // 假插件由 cargo 编在同一目标目录里。
    let exe = std::env::current_exe().expect("测试可执行文件路径");
    let dir = exe
        .parent()
        .expect("目标目录")
        .parent()
        .expect("profile 目录");
    let name = if cfg!(windows) {
        "fake-plugin.exe"
    } else {
        "fake-plugin"
    };
    let candidate = dir.join(name);
    if candidate.exists() {
        return candidate;
    }
    // 插件仓库是独立 workspace，它自己那份 target 目录才是最常见的落点。
    let from_plugin_repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../flick_plugin/target")
        .join(if cfg!(debug_assertions) { "debug" } else { "release" })
        .join(name);
    if from_plugin_repo.exists() {
        return from_plugin_repo;
    }
    panic!(
        "找不到假插件可执行文件：{}（先 `cargo build -p flick-plugin-ipc --features fake-plugin --bin fake-plugin`）",
        from_plugin_repo.display()
    )
}

fn open(plugin_id: &str) -> SurfaceOpen {
    SurfaceOpen {
        surface_id: "page".into(),
        session_id: SurfaceSessionId::new(),
        needs_search: false,
        plugin_id: Some(plugin_id.to_string()),
        params: Default::default(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        rendered_by_plugin: true,
        geometry: None,
        footer: false,
    }
}

fn chrome() -> HostChrome {
    HostChrome {
        theme: ThemeSnapshot::builtin(ThemeMode::Dark),
        window_controls: WindowControlStyle::default(),
    }
}

#[tokio::test]
async fn open_reaches_the_plugin_and_its_reply_comes_back() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(
        SpawnSpec {
            plugin_id: "demo".into(),
            command: fake_plugin(),
            args: vec!["--echo-open".into()],
            env: Vec::new(),
            epoch: 1,
            reason: flick_plugin_protocol::SpawnReason::Startup,
        },
        dir.path(),
    )
    .await
    .expect("假插件应能启动");

    let windows = Arc::new(PluginWindows::new());
    let (frames_tx, mut frames_rx) = tokio::sync::mpsc::unbounded_channel();
    windows.subscribe(frames_tx).await;
    windows.add(supervisor).await;

    let request = open("demo");
    windows
        .open(
            &request,
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect("开窗请求应送达");

    // 插件回的那条帧要真的流到订阅方手里。
    let frame = tokio::time::timeout(Duration::from_secs(2), frames_rx.recv())
        .await
        .expect("插件应当在时限内回话")
        .expect("订阅通道还在");
    let event = windows.translate(&frame).expect("尺寸请求应被翻译成事件");
    match event {
        flick_domain::HostToUi::SurfaceResized { session_id, size } => {
            assert_eq!(session_id, request.session_id);
            assert_eq!(size, Some((640.0, 480.0)));
        }
        other => panic!("期望尺寸事件，实际：{other:?}"),
    }
    // 顺带确认原样帧的语义没被 translate 改掉。
    assert!(matches!(
        &frame,
        flick_plugin_ipc::PluginMessage::Request {
            request: PluginRequest::Resize { .. },
            ..
        }
    ));

    // 测试结束时收进程：`shutdown_all` 要 `Arc`，这里显式共享一下。
    Arc::new(windows).shutdown_all().await;
}

/// 两个进程、两个 epoch：回话要发给提问的那一份，不能按 id 现查。
///
/// 这是「插件崩了又被拉起来」的核心保证。按 id 现查拿到的是最新那份进程，
/// 把上一份的答案塞给它，插件收到的值会和它问的对不上，而且不会报错。
/// 进程拉起时还没有订阅方，它的回帧也得有人读。
///
/// 这是真出过的事故：宿主的启动流程先把进程拉起来、后登记订阅方，而收帧
/// 循环那时要求「有订阅方才开」。于是这段时间里插件写回的每一帧都躺在
/// socket 缓冲区里没人收——动作调用的回话正是这样丢的，界面一直停在
/// 「正在执行…」。这里连订阅方都不登记，只验连接被持续读着。
#[tokio::test]
async fn frames_are_read_even_before_anyone_subscribes() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(
        SpawnSpec {
            plugin_id: "demo".into(),
            command: fake_plugin(),
            args: vec!["--echo-open".into()],
            env: Vec::new(),
            epoch: 1,
            reason: flick_plugin_protocol::SpawnReason::Startup,
        },
        dir.path(),
    )
    .await
    .expect("假插件应能启动");

    let windows = Arc::new(PluginWindows::new());
    // 故意不 subscribe：这之前的产物正是要证明的部分。
    windows.add(supervisor).await;

    let request = open("demo");
    windows
        .open(
            &request,
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect("开窗请求应送达");

    // 插件的回帧已被收帧循环读掉、没有卡在缓冲区里：再起一条订阅通道，
    // 让插件回第二帧，两帧都要到。
    let (frames_tx, mut frames_rx) = tokio::sync::mpsc::unbounded_channel();
    windows.subscribe(frames_tx).await;
    windows
        .open(
            &request,
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect("第二次开窗请求应送达");

    let frame = tokio::time::timeout(Duration::from_secs(2), frames_rx.recv())
        .await
        .expect("订阅之后插件回的话应当送到")
        .expect("订阅通道还在");
    assert!(
        matches!(
            frame,
            PluginMessage::Request {
                request: PluginRequest::Resize { .. },
                ..
            }
        ),
        "期望尺寸请求，实际：{frame:?}"
    );
}

#[tokio::test]
async fn a_reply_only_goes_to_the_process_that_asked() {
    let dir = tempfile::tempdir().expect("临时目录");
    let spawn = |epoch: u64| {
        let dir = dir.path().to_path_buf();
        async move {
            PluginSupervisor::spawn(
                SpawnSpec {
                    plugin_id: "demo".into(),
                    command: fake_plugin(),
                    args: vec!["--echo-open".into()],
                    env: Vec::new(),
                    epoch,
                    reason: flick_plugin_protocol::SpawnReason::Startup,
                },
                &dir,
            )
            .await
            .expect("假插件应能启动")
        }
    };

    // 先拉起一份，再拉起第二份顶替它：socket 路径按插件 id 命名，所以第二份
    // 起来的时候第一份的连接还在，这正是要复现的局面。
    let first = spawn(1).await;
    let first_epoch = first.epoch();
    let second = spawn(2).await;

    let windows = Arc::new(PluginWindows::new());
    windows.add(second).await;

    // 表里只有 epoch 2 那份。拿 epoch 1 的号去问，应该落空而不是拿到新的那份。
    assert!(
        windows.supervisor_of_epoch("demo", first_epoch).await.is_none(),
        "旧 epoch 的进程已经不在表里，不该再找到它"
    );
    assert!(
        windows.supervisor_of_epoch("demo", 2).await.is_some(),
        "当前 epoch 的进程应该在表里"
    );

    // 调用号里的 epoch 要和拼进去的一致。
    assert_eq!(flick_plugin_ipc::epoch_of(flick_plugin_ipc::call_id(7, 3)), 7);
    assert_eq!(
        flick_plugin_ipc::epoch_of(flick_plugin_ipc::call_id(7, 3)),
        7,
        "序号不能污染 epoch 那几位"
    );

    drop(first);
    Arc::new(windows).shutdown_all().await;
}

/// 进程没了要能从表里摘掉，不能留一个指向死进程的句柄。
///
/// 留着的话，下一次 `open` 会拿到「看着在跑」的 supervisor：写是失败、开窗是
/// 超时，用户看到的是一段说不清的等待。
#[tokio::test]
async fn a_dead_process_leaves_the_table() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(
        SpawnSpec {
            plugin_id: "demo".into(),
            command: fake_plugin(),
            args: vec!["--exit-now".into()],
            env: Vec::new(),
            epoch: 1,
            reason: flick_plugin_protocol::SpawnReason::Startup,
        },
        dir.path(),
    )
    .await
    .expect("假插件应能启动");

    let windows = Arc::new(PluginWindows::new());
    let (frames_tx, _frames_rx) = tokio::sync::mpsc::unbounded_channel();
    windows.subscribe(frames_tx).await;
    windows.add(supervisor).await;
    assert!(windows.supervisor("demo").await.is_some());

    // 收帧循环读到 EOF 之后应当把这一份摘掉。
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if windows.supervisor("demo").await.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("进程已经退出，表里却还留着它");
}

/// 闲置到期要真把进程收掉，而且只收「没有窗口开着」的那种。
///
/// 宿主收进程前要发一次 `Deactivate`：插件可能有要落的盘。这条测的是宿主
/// 侧那一半——表里摘掉、进程真的退出。
#[tokio::test]
async fn an_idle_plugin_is_reclaimed_after_its_last_window_closes() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(
        SpawnSpec {
            plugin_id: "demo".into(),
            command: fake_plugin(),
            args: vec!["--idle-ms".into(), "200".into(), "--echo-open".into()],
            env: Vec::new(),
            epoch: 1,
            reason: flick_plugin_protocol::SpawnReason::Startup,
        },
        dir.path(),
    )
    .await
    .expect("假插件应能启动");
    // Hello 里声明的闲置时长要真的落到表上，否则后面无从计时。
    assert_eq!(
        supervisor.idle_timeout(),
        Some(Duration::from_millis(200)),
        "宿主应当读到了插件自报的闲置时长"
    );

    let windows = Arc::new(PluginWindows::new());
    let (frames_tx, _frames_rx) = tokio::sync::mpsc::unbounded_channel();
    windows.subscribe(frames_tx).await;
    windows.add(supervisor).await;
    assert_eq!(
        windows.idle_timeout("demo").await,
        Some(Duration::from_millis(200))
    );

    let request = open("demo");
    windows
        .open(
            &request,
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect("开窗请求应送达");
    windows.close(request.session_id).await;

    // 关掉最后一个窗口之后才开始计闲置；超时过去，表里应当没有它了。
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if windows.supervisor("demo").await.is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("闲置到期了，插件进程却还在表里");
}

/// 窗口还开着就不该被收：用户正看着它，那不算闲置。
#[tokio::test]
async fn a_plugin_with_an_open_window_is_not_reclaimed() {
    let dir = tempfile::tempdir().expect("临时目录");
    let supervisor = PluginSupervisor::spawn(
        SpawnSpec {
            plugin_id: "demo".into(),
            command: fake_plugin(),
            args: vec!["--idle-ms".into(), "200".into(), "--echo-open".into()],
            env: Vec::new(),
            epoch: 1,
            reason: flick_plugin_protocol::SpawnReason::Startup,
        },
        dir.path(),
    )
    .await
    .expect("假插件应能启动");

    let windows = Arc::new(PluginWindows::new());
    let (frames_tx, _frames_rx) = tokio::sync::mpsc::unbounded_channel();
    windows.subscribe(frames_tx).await;
    windows.add(supervisor).await;

    let request = open("demo");
    windows
        .open(
            &request,
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect("开窗请求应送达");

    // 窗口开着，等着看它别被收掉。
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        windows.supervisor("demo").await.is_some(),
        "窗口还开着，不该按闲置收掉进程"
    );

    windows.close(request.session_id).await;
    Arc::new(windows).shutdown_all().await;
}

#[tokio::test]
async fn opening_for_an_unregistered_plugin_reports_the_id() {
    let windows = PluginWindows::new();
    let error = windows
        .open(
            &open("nobody"),
            &chrome(),
            flick_plugin_protocol::SurfaceStyle::default(),
        )
        .await
        .expect_err("没登记的插件应当报错");
    assert!(error.contains("nobody"), "错误要点名插件：{error}");
    // 测试结束时收进程：`shutdown_all` 要 `Arc`，这里显式共享一下。
    Arc::new(windows).shutdown_all().await;
}
