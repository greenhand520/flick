//! 宿主侧：为一个插件拉起进程、接受它的连接、转发消息。
//!
//! 用 Unix socket 而不是 stdin/stdout：插件崩溃时 socket 立刻断开，宿主不必
//! 为「进程死了但管道还在」写心跳。代价是启动要按顺序——先 `bind` 再
//! `spawn`，见 [`PluginSupervisor::spawn`]。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use std::sync::Arc;

use flick_domain::SurfaceSessionId;
use tokio::net::UnixListener;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::{Connection, HostMessage, PluginMessage, WireError};

/// 等插件连上来的上限。
///
/// 超时是必要的：插件二进制路径写错、动态库缺失时进程会立刻退出，`accept`
/// 却永远等不到人——没有超时，宿主启动就挂死在这里。
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

/// 等插件发出首帧 `Hello` 的上限。
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// 等插件优雅退出的上限；超过就杀进程。
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// 拉起一个插件进程需要的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    /// 插件 id，必须与插件 `Hello` 里自报的一致。
    pub plugin_id: String,
    /// 可执行文件路径（插件目录下的可执行文件）。
    pub command: PathBuf,
    /// 额外参数；宿主会再追加 `--socket <path>`。
    pub args: Vec<String>,
    /// 要交给插件的环境变量 `(键, 值)`。
    ///
    /// `Command` 会继承宿主的环境，但插件不该依赖这一事实：它要用的路径由
    /// 宿主显式指定（比如插件目录），否则同一个插件在「从终端启动」和「从
    /// 桌面启动」两种情况下会看到不同的环境。
    pub env: Vec<(String, String)>,
}

/// 插件的 socket 路径：`<runtime_dir>/plugins/<plugin_id>.sock`。
///
/// 按插件 id 而不是 pid 命名：同一插件重复拉起时新旧进程用同一个路径，
/// [`PluginSupervisor::spawn`] 里的预清理才有意义。
pub fn socket_path(runtime_dir: &Path, plugin_id: &str) -> PathBuf {
    runtime_dir
        .join("plugins")
        .join(format!("{plugin_id}.sock"))
}

/// 交给插件的窗口请求，以及「宿主这边在等结果」的回执通道。
///
/// 插件必须先回 [`PluginWindowReply::Opened`]，宿主才认为这扇窗已经开出来；
/// 否则界面会一直等着一个永远不出现的窗口。
struct WindowRequest {
    message: HostMessage,
    reply: oneshot::Sender<PluginWindowReply>,
}

/// 插件对一次开窗请求的答复。
pub enum PluginWindowReply {
    /// 窗口已经开出来了。
    Opened,
    /// 插件拒绝或开不出来，附原因。
    Failed(String),
    /// 插件进程已经断了，请求没有被处理。
    Disconnected,
}

/// 一个正在运行的插件进程。
pub struct PluginSupervisor {
    plugin_id: String,
    child: Child,
    /// 单条连接既发也收，读与写必须互斥，否则两边的帧会交错。
    connection: Arc<Mutex<Connection>>,
    /// 宿主 → 插件的待发消息。
    outbound: mpsc::UnboundedSender<WindowRequest>,
    /// 本进程创建的 socket 文件；`Drop` 时删掉，免得下次启动被陈旧的
    /// `AddrInUse` 挡住。
    socket: PathBuf,
    /// 插件在 `Hello` 里自报的 Surface 元数据。
    ///
    /// 首帧只有握手这一处读得到，读掉就没了；而宿主正需要它把
    /// `<plugin_id>/<surface_id>` 解析成可打开的条目，所以留在这里转交。
    surfaces: Vec<(String, flick_domain::NativeSurfaceMeta)>,
}

impl PluginSupervisor {
    /// 拉起进程并等它连上来。
    ///
    /// 先 `bind` 再 `spawn`：反过来的话插件会在监听建好之前就 `connect`，
    /// 那是一次必然失败的启动。首帧必须是自报 id 相符的 `Hello`——否则
    /// 任何本地进程都能抢先连上这个 socket 冒充插件。
    pub async fn spawn(spec: SpawnSpec, runtime_dir: &Path) -> Result<Self, WireError> {
        let path = socket_path(runtime_dir, &spec.plugin_id);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // 上次异常退出会留下同名 socket 文件，不删的话 `bind` 报 `AddrInUse`。
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;

        let mut command = Command::new(&spec.command);
        command
            .args(&spec.args)
            .envs(spec.env.iter().map(|(key, value)| (key, value)))
            .arg("--socket")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // stderr 交给 daemon 的日志：插件崩溃时的 panic 只有这里看得到。
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                return Err(WireError::Io(error));
            }
        };

        // 让 `accept` 与「子进程先退出」赛跑。
        //
        // 只加超时是不够的：路径写错、动态库缺失时子进程立刻死掉，可 socket
        // 文件还在，`accept` 会一声不响地等满整个超时，用户看到的是启动卡住
        // 十秒才报错。
        let stream = tokio::select! {
            accepted = tokio::time::timeout(ACCEPT_TIMEOUT, listener.accept()) => {
                match accepted {
                    Ok(Ok((stream, _addr))) => stream,
                    Ok(Err(error)) => {
                        let _ = child.kill().await;
                        let _ = std::fs::remove_file(&path);
                        return Err(WireError::Io(error));
                    }
                    Err(_elapsed) => {
                        let _ = child.kill().await;
                        let _ = std::fs::remove_file(&path);
                        return Err(WireError::Rejected(format!(
                            "在 {} 秒内没有连上来",
                            ACCEPT_TIMEOUT.as_secs()
                        )));
                    }
                }
            }
            status = child.wait() => {
                let _ = std::fs::remove_file(&path);
                let detail = match status {
                    Ok(status) => format!("提前退出（{status}）"),
                    Err(error) => format!("状态不可读：{error}"),
                };
                return Err(WireError::Rejected(format!("插件进程没有连上来就{detail}")));
            }
        };

        let mut connection = Connection::from_stream(stream);
        // 首帧同样要限时：连接已经建立，但一个「连上就不说话」的进程能让
        // `read_plugin` 一直等下去，宿主启动照样卡死。
        let hello = match tokio::time::timeout(HELLO_TIMEOUT, connection.read_plugin()).await {
            Ok(result) => result,
            Err(_elapsed) => {
                let _ = child.kill().await;
                let _ = std::fs::remove_file(&path);
                return Err(WireError::Rejected(format!(
                    "连上后 {} 秒内没有发出 Hello",
                    HELLO_TIMEOUT.as_secs()
                )));
            }
        };
        let reported = match &hello {
            Ok(PluginMessage::Hello { plugin_id, .. }) => Some(plugin_id.as_str()),
            _ => None,
        };
        if reported != Some(spec.plugin_id.as_str()) {
            // 杀进程前先把原因写进日志：这个失败到了用户那边只会表现为
            // 「插件打不开」，没有这条就无从查起。
            let reason = match &hello {
                Ok(other) => format!("首帧不是 Hello，实际是 {other:?}"),
                Err(error) => format!("首帧读不出来：{error}"),
            };
            tracing::warn!(plugin_id = %spec.plugin_id, %reason, "插件启动校验失败");
            let _ = child.kill().await;
            let _ = std::fs::remove_file(&path);
            return Err(WireError::Rejected(reason));
        }
        // 校验过了，首帧里的 Surface 清单就是这份进程唯一的自我描述；这条
        // 之后再也读不到它（首帧已经消费掉），所以现在收下来。
        let surfaces = match hello {
            Ok(PluginMessage::Hello { surfaces, .. }) => surfaces,
            _ => Vec::new(),
        };

        connection
            .write_host(&HostMessage::Welcome {
                host_version: env!("CARGO_PKG_VERSION").to_string(),
            })
            .await?;
        let connection = Arc::new(Mutex::new(connection));
        // 收发分头跑：宿主的 `open_window` 是同步路径上的 `await`，写通道一旦
        // 被插件回写的消息堵住，两边就会互相等死。
        let (outbound, pending) = mpsc::unbounded_channel::<WindowRequest>();
        spawn_writer(Arc::clone(&connection), pending);
        Ok(Self {
            plugin_id: spec.plugin_id,
            child,
            connection,
            outbound,
            socket: path,
            surfaces,
        })
    }

    /// 插件在 `Hello` 里自报的 Surface 元数据。
    pub fn surfaces(&self) -> &[(String, flick_domain::NativeSurfaceMeta)] {
        &self.surfaces
    }

    /// 插件 id。
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// 发一条消息给插件。
    pub async fn send(&mut self, message: &HostMessage) -> Result<(), WireError> {
        self.connection.lock().await.write_host(message).await
    }

    /// 收插件的一条消息。
    ///
    /// 收 `&self` 而不是 `&mut self`：进程句柄到处按 `Arc` 共享，收帧循环
    /// 要和别的持有者并存；并发语义由内部那把连接锁保证。
    pub async fn recv(&self) -> Result<PluginMessage, WireError> {
        self.connection.lock().await.read_plugin().await
    }

    /// 请插件开一扇窗，并等它确认已经开出来。
    ///
    /// `OpenWindow` 与其它的「发给插件听」的消息不同：宿主开完窗还要继续
    /// 用这扇窗（推搜索词、收底栏），所以必须确认对方真的接下了。这里回
    /// [`PluginWindowReply::Opened`] 只表示**宿主把请求写进了连接**；插件
    /// 若因为找不到 Surface 等自身原因开不出来，会紧接着发一条
    /// `HostMessage` 之外的失败回执由上层记录。
    pub async fn open_window(&self, message: HostMessage) -> Result<PluginWindowReply, WireError> {
        let (reply, wait) = oneshot::channel();
        if self
            .outbound
            .send(WindowRequest { message, reply })
            .is_err()
        {
            return Ok(PluginWindowReply::Disconnected);
        }
        match wait.await {
            Ok(reply) => Ok(reply),
            // 发送端随写通道一起消失：进程没了或者写侧出错。
            Err(_) => Ok(PluginWindowReply::Disconnected),
        }
    }

    /// 让插件关掉某扇窗。
    ///
    /// 窗口归插件进程管，宿主只能请求、不能自己拆；这条不等回执，
    /// 插件那边关了或早就没了都不影响宿主继续。
    pub fn close_window(&self, session_id: SurfaceSessionId) {
        let (reply, _wait) = oneshot::channel();
        let _ = self.outbound.send(WindowRequest {
            message: HostMessage::CloseWindow { session_id },
            reply,
        });
    }

    /// 优雅退出；插件不理会就杀掉，返回它是否乖乖退了。
    pub async fn shutdown(mut self) -> bool {
        // 连接可能在插件已退出后再写，失败无所谓——接下来看进程状态。
        let _ = self.send(&HostMessage::Shutdown(())).await;
        match tokio::time::timeout(SHUTDOWN_TIMEOUT, self.child.wait()).await {
            Ok(Ok(_status)) => true,
            Ok(Err(error)) => {
                tracing::warn!(plugin_id = %self.plugin_id, %error, "等待插件退出失败");
                false
            }
            Err(_elapsed) => {
                tracing::warn!(plugin_id = %self.plugin_id, "插件未在时限内退出，强制结束");
                let _ = self.child.kill().await;
                false
            }
        }
    }
}

/// 把待发消息依次写进连接，插件回写的内容不会堵住宿主。
fn spawn_writer(
    connection: Arc<Mutex<Connection>>,
    mut pending: mpsc::UnboundedReceiver<WindowRequest>,
) {
    tokio::spawn(async move {
        while let Some(request) = pending.recv().await {
            let written = connection.lock().await.write_host(&request.message).await;
            let reply = match written {
                Ok(()) => PluginWindowReply::Opened,
                Err(error) => {
                    // 写不出去就是进程没了；之后也不会有回执，直接收摊。
                    let _ = request.reply.send(PluginWindowReply::Disconnected);
                    tracing::debug!(%error, "插件连接写失败，停止发送");
                    return;
                }
            };
            let _ = request.reply.send(reply);
        }
    });
}

impl Drop for PluginSupervisor {
    fn drop(&mut self) {
        // 进程由 `kill_on_drop` 兜底；这里只清 socket 文件。
        let _ = std::fs::remove_file(&self.socket);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn socket_path_lives_under_the_runtime_dir() {
        assert_eq!(
            socket_path(Path::new("/run/user/1000/flick"), "demo"),
            PathBuf::from("/run/user/1000/flick/plugins/demo.sock")
        );
    }

    #[test]
    fn spec_keeps_the_plugin_id_verbatim() {
        let spec = SpawnSpec {
            plugin_id: "flick.builtin.symbol".into(),
            command: PathBuf::from("/usr/bin/true"),
            args: Vec::new(),
            env: Vec::new(),
        };
        assert_eq!(spec.plugin_id, "flick.builtin.symbol");
    }

    /// 连上来就死、一句话不说的「插件」：用 `true` 冒充，它 exit 0 但从不
    /// `connect`。必须报错而不是一直等。
    #[tokio::test]
    async fn a_plugin_that_never_connects_fails_fast() {
        let dir = tempfile::tempdir().expect("临时目录");
        let spec = SpawnSpec {
            plugin_id: "silent".into(),
            command: PathBuf::from("/bin/true"),
            args: Vec::new(),
            env: Vec::new(),
        };
        let started = std::time::Instant::now();
        let error = match PluginSupervisor::spawn(spec, dir.path()).await {
            Ok(supervisor) => panic!("不该启动成功，却拿到 {}", supervisor.plugin_id()),
            Err(error) => error,
        };
        assert!(matches!(error, WireError::Rejected(_)), "实际：{error:?}");
        // 关键是不能真等满 10 秒的超时：进程一退出就该失败。
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "等了 {:?}，说明没在进程退出时提前失败",
            started.elapsed()
        );
    }

    /// 二进制根本不存在。
    #[tokio::test]
    async fn a_missing_binary_is_an_io_error() {
        let dir = tempfile::tempdir().expect("临时目录");
        let spec = SpawnSpec {
            plugin_id: "ghost".into(),
            command: dir.path().join("nope"),
            args: Vec::new(),
            env: Vec::new(),
        };
        let error = match PluginSupervisor::spawn(spec, dir.path()).await {
            Ok(supervisor) => panic!("不该启动成功，却拿到 {}", supervisor.plugin_id()),
            Err(error) => error,
        };
        assert!(matches!(error, WireError::Io(_)), "实际：{error:?}");
    }
}
