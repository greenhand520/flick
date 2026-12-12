//! 一个最小的「插件进程」，只给 supervisor 的集成测试当靶子。
//!
//! 用本 crate 自己的 [`Connection`] 说话，因此这条链路上的序列化、帧格式、
//! 握手顺序都在测试里被真实走了一遍——比手工拼 MessagePack 可靠得多。
//!
//! 行为由参数决定：
//! - `--socket <path>`：要连的 socket（必填）。
//! - `--report-as <id>`：`Hello` 里自报的 id，默认取 `--as`，缺省 `demo`。
//! - `--no-hello`：连上但什么都不发，用来测首帧校验。
//! - `--ignore-shutdown`：收到 `Shutdown` 也不退出，用来测强杀路径。
//! - `--echo-open`：收到 `OpenWindow` 就回一条 `PluginRequest::Resize`，
//!   用来测宿主能不能把插件的窗口请求接回去。

use std::path::PathBuf;

use flick_plugin_ipc::{Connection, HostMessage, PluginMessage, PluginRequest};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| -> Option<String> {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    let socket = flag("--socket").expect("缺 --socket");
    let reported = flag("--report-as")
        .or_else(|| flag("--as"))
        .unwrap_or_else(|| "demo".to_string());
    let no_hello = args.iter().any(|arg| arg == "--no-hello");
    let ignore_shutdown = args.iter().any(|arg| arg == "--ignore-shutdown");
    let echo_open = args.iter().any(|arg| arg == "--echo-open");

    let mut connection = match Connection::connect(&PathBuf::from(&socket)).await {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!("假插件连不上 {socket}：{error}");
            std::process::exit(2);
        }
    };

    if !no_hello {
        let hello = PluginMessage::Hello {
            plugin_id: reported,
            surfaces: Vec::new(),
        };
        if let Err(error) = connection.write_plugin(&hello).await {
            eprintln!("假插件写 Hello 失败：{error}");
            std::process::exit(3);
        }
    }

    loop {
        match connection.read_host().await {
            Ok(HostMessage::Shutdown(())) if ignore_shutdown => {
                // 故意赖着不走，给强杀路径制造机会。
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            Ok(HostMessage::Shutdown(())) => return,
            Ok(HostMessage::OpenWindow { session_id, .. }) if echo_open => {
                // 真实插件此时会自己开窗；这里只回一条尺寸请求，证明「宿主请求
                // 开窗 → 插件接住 → 插件回话」这一整圈是通的。
                let reply = PluginMessage::Request {
                    session_id,
                    request: PluginRequest::Resize {
                        min: Some((640.0, 480.0)),
                        max: Some((640.0, 480.0)),
                    },
                };
                if connection.write_plugin(&reply).await.is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(_) => return,
        }
    }
}
