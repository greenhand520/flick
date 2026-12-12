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
use flick_plugin_ipc::{PluginRequest, PluginSupervisor, SpawnSpec};

/// 把源码里的模块拉进来：`plugin_windows` 是二进制 crate 的模块。
#[allow(dead_code)]
#[path = "../src/plugin_windows.rs"]
mod plugin_windows;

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
    panic!(
        "找不到假插件可执行文件：{}（先 `cargo build -p flick-plugin-ipc --features fake-plugin --bin fake-plugin`）",
        candidate.display()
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
