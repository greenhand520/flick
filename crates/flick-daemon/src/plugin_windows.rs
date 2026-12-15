//! 宿主侧：把 Surface 窗口的请求投给插件进程。
//!
//! 窗口由插件进程自己开、自己画（`SurfaceOpen::rendered_by_plugin`）时，宿主
//! 这边只剩三件事：
//!
//! 1. **开**：动作返回的 Surface 到了，把主题、样式、尺寸一并装进 `OpenWindow`
//!    发过去；
//! 2. **改**：插件想调尺寸时会从连接上发回来，宿主转成
//!    `HostToUi::SurfaceResized` 让外壳改窗；
//! 3. **关**：Surface 会话结束（面板收起、表面被替换），发 `CloseWindow`，
//!    否则插件那边的窗口会一直挂在屏幕上。
//!
//! 尺寸在这里就算好，不走「外壳来问」的往返：外壳手里没有插件的视图，问它
//! 没有答案，而守护进程本来就拿得到 `SurfaceOpen` 里的 `needs_search` 与
//! `geometry`，算得出来。

use std::collections::HashMap;
use std::sync::Arc;

use flick_domain::theme::ThemeSnapshot;
use flick_domain::{HostToUi, NativeSurfaceMeta, WindowControlStyle};
use flick_domain::{SurfaceOpen, SurfaceSessionId};
use flick_plugin_ipc::{HostMessage, PluginMessage, PluginRequest, PluginSupervisor};
use flick_plugin_protocol::SurfaceStyle;
use tokio::sync::{Mutex, mpsc};

/// 单条连接的收帧循环：读到一条插件消息就投给所有订阅方。
///
/// 连接是独占的（读写都要锁），所以整个进程只能有这一条读循环——多开一条
/// 两条帧会互相截断。
async fn read_frames(
    plugin_id: String,
    epoch: u64,
    supervisor: Arc<PluginSupervisor>,
    shared: SharedState,
    listeners: Arc<Mutex<Vec<mpsc::UnboundedSender<PluginMessage>>>>,
) {
    loop {
        let message = supervisor.recv().await;
        match message {
            Ok(message) => {
                // 宿主某次调用（`Deactivate`）的回话不该再往下发：它是给
                // 等在那张表上的人看的，转给外壳只会让下拉里的人看见一帧
                // 没有意义的内部消息。
                if let PluginMessage::CallResult { seq, result, value } = &message {
                    if supervisor.has_pending_call(*seq).await {
                        supervisor.resolve_call(*seq, result.clone()).await;
                        continue;
                    }
                    // 也可能是某次动作调用的回话：那一路的等待位在这张表里。
                    if shared.resolve_action(*seq, result.clone(), value.clone()).await {
                        continue;
                    }
                }
                // 插件自己发起的动作（在它自己的窗口里点的）不走调用通道，
                // 只有一条 `Outcome`。宿主照样要知道它跑完了，否则这笔账永远
                // 挂在「正在跑」那一栏。
                if let PluginMessage::Outcome { .. } = &message {
                    shared.mark_busy(&plugin_id, -1).await;
                }
                // 每个订阅方截至当下都该收到：投递失败说明那一端关了，就地摘掉。
                let mut sinks = listeners.lock().await;
                sinks.retain(|sink| sink.send(message.clone()).is_ok());
            }
            Err(error) => {
                // 连接断了就是进程没了：可能正常退出，也可能崩了。不管哪种，
                // 表里那份句柄都指向一个死进程——留着它，后面 `open` 会拿到
                // 一个「看着在跑」的 supervisor，写是失败、开窗是超时。
                tracing::debug!(%plugin_id, epoch, %error, "插件连接结束，收帧循环退出");
                // 进程没了，它名下等着的动作调用再也不会有人答。
                shared.fail_actions(&plugin_id, "插件进程已退出").await;
                break;
            }
        }
    }
}

/// 收帧任务要能碰的那几样东西。
///
/// 收帧是为每个进程单独开的一条任务，它要回头改进程表里的共享账本（谁在跑
/// 什么、谁在等结果）。直接传整张 `PluginWindows` 会因为生命周期纠缠写不
/// 干净，这里只交出真正要用的那几个 `Arc`。
#[derive(Clone)]
struct SharedState {
    pending_actions: Arc<Mutex<HashMap<u64, PendingAction>>>,
    busy: Arc<Mutex<HashMap<String, usize>>>,
}

impl SharedState {
    /// 某次动作调用回来了；没人等就返回 false。
    async fn resolve_action(
        &self,
        seq: u64,
        result: Result<(), String>,
        value: Option<serde_json::Value>,
    ) -> bool {
        let Some(action) = self.pending_actions.lock().await.remove(&seq) else {
            return false;
        };
        let plugin_id = action.plugin_id.clone();
        match result {
            // 调用本身失败了（没有这个动作、入参解不开）。这不算动作结果，
            // 用户该看到的是一句报错，不是一个「成功地什么都没做」。
            Err(message) => {
                let _ = action.sender.send(Err(message));
            }
            Ok(()) => {
                let outcome = value
                    .map(|value| serde_json::from_value::<flick_plugin::ActionOutcome>(value));
                let outcome = match outcome {
                    Some(Ok(outcome)) => Ok(outcome),
                    Some(Err(error)) => Err(format!("动作结果解不开：{error}")),
                    // 插件答应成功了却没给结果：不假装它是 `Data(null)`。
                    None => Err("插件没有送回动作结果".to_string()),
                };
                let _ = action.sender.send(outcome);
            }
        }
        self.mark_busy(&plugin_id, -1).await;
        true
    }

    async fn mark_busy(&self, plugin_id: &str, delta: isize) {
        let mut busy = self.busy.lock().await;
        let entry = busy.entry(plugin_id.to_string()).or_insert(0);
        if delta > 0 {
            *entry += delta as usize;
        } else {
            *entry = entry.saturating_sub(delta.unsigned_abs());
            if *entry == 0 {
                busy.remove(plugin_id);
            }
        }
    }

    async fn fail_actions(&self, plugin_id: &str, reason: &str) {
        let mut pending = self.pending_actions.lock().await;
        let doomed: Vec<u64> = pending
            .iter()
            .filter(|(_, action)| action.plugin_id == plugin_id)
            .map(|(seq, _)| *seq)
            .collect();
        for seq in doomed {
            if let Some(action) = pending.remove(&seq) {
                let _ = action.sender.send(Err(reason.to_string()));
            }
        }
        self.busy.lock().await.remove(plugin_id);
    }
}

impl PluginWindows {
    /// 把这张进程表接到运行时：之后清单里声明、本进程没实现的动作就能点了。
    ///
    /// 顺序有讲究——先注入转发器，再给每个进程外插件补注册它清单里的动作。
    /// 宿主的动作调用是**按注册表**找过来的，注册表里没有这条动作，根本没有
    /// 任何一条路能走到插件进程。
    pub async fn attach_to_runtime(self: &Arc<Self>, runtime: &flick_runtime::ActionRuntime) {
        runtime
            .set_remote_action_forwarder(Arc::new(WindowsForwarder(Arc::clone(self))))
            .await;
        let ids = runtime.registered_plugin_ids().await;
        let mut attached = 0;
        for plugin_id in ids {
            attached += runtime.attach_remote_actions(&plugin_id).await;
        }
        if attached > 0 {
            tracing::info!(count = attached, "attached sub-process plugin actions");
        }
    }
}

/// 把注册表里的远端动作接到这张进程表上。
///
/// 注册表只知道自己有一批「实现在别处」的动作，具体怎么送出去是宿主的事：
/// 拉起进程、发一帧、等回话、把结果翻回 `ActionOutcome`。
struct WindowsForwarder(Arc<PluginWindows>);

#[async_trait::async_trait]
impl flick_runtime::plugins::sub_process::ActionForwarder for WindowsForwarder {
    async fn forward(
        &self,
        plugin_id: &str,
        action_id: flick_plugin::ActionId,
        input: flick_plugin::ActionInput,
        cancellation: Arc<dyn flick_plugin::Cancellation>,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError> {
        self.0
            .run_remote_action(plugin_id, action_id.as_str(), input, cancellation)
            .await
    }
}

/// 插件进程的拉起方。
///
/// [`PluginWindows`] 要能按需拉起（Lazy 插件第一次被用到、崩了以后重启），
/// 但它自己不知道可执行文件在哪——那是 `bootstrap` 的知识。把这部分做成一个
/// 可替换的钩子：守护进程注入真的拉起逻辑，测试注入一个什么都拉不起来的，
/// 免得为了测一张进程表去准备一份真实的插件二进制。
#[derive(Clone)]
pub struct Spawner {
    dirs: std::sync::Arc<flick_data::DataDirectories>,
    runtime_dir: std::sync::Arc<std::path::PathBuf>,
    epochs: std::sync::Arc<crate::epochs::EpochCounter>,
}

impl Spawner {
    pub fn new(
        dirs: std::sync::Arc<flick_data::DataDirectories>,
        runtime_dir: std::path::PathBuf,
        epochs: std::sync::Arc<crate::epochs::EpochCounter>,
    ) -> Self {
        Self {
            dirs,
            runtime_dir: std::sync::Arc::new(runtime_dir),
            epochs,
        }
    }

    /// 拉起一份新进程并等它握手。
    pub async fn spawn(
        &self,
        plugin_id: &str,
        reason: flick_plugin_ipc::SpawnReason,
    ) -> Result<PluginSupervisor, String> {
        let epoch = self.epochs.next();
        let supervisor = crate::epochs::spawn_sub_process(
            &self.dirs,
            &self.runtime_dir,
            plugin_id,
            epoch,
            reason,
        )
        .await?;
        tracing::info!(%plugin_id, epoch, ?reason, "插件进程已拉起");
        Ok(supervisor)
    }
}

/// 睡醒了再看一眼：这段时间里没有新窗口、也没有新起见才算闲置。
///
/// 拆成自由函数只为一件事：`close` 拿到的是 `&self`，而任务要活过这次调用，
/// 所以只能把真正要用的三张表按 `Arc` 带进去。
async fn reclaim_if_idle(
    owners: Arc<Mutex<HashMap<SurfaceSessionId, String>>>,
    supervisors: Arc<Mutex<HashMap<String, Arc<PluginSupervisor>>>>,
    idle_timeouts: Arc<Mutex<HashMap<String, std::time::Duration>>>,
    busy: Arc<Mutex<HashMap<String, usize>>>,
    plugin_id: String,
) {
    let still_open = owners
        .lock()
        .await
        .values()
        .filter(|owner| **owner == plugin_id)
        .count();
    if still_open > 0 {
        return;
    }
    // 没有窗口，但也许正在跑一个动作：复制大文件、拉一份数据。这会儿把进程
    // 收掉，用户看到的是「点了没反应」。这次不收，下次判定再看——动作总会完。
    if busy.lock().await.get(&plugin_id).is_some_and(|count| *count > 0) {
        tracing::debug!(%plugin_id, "插件还有动作在跑，这次不回收");
        return;
    }
    let supervisor = { supervisors.lock().await.get(&plugin_id).cloned() };
    let Some(supervisor) = supervisor else {
        return;
    };
    let epoch = supervisor.epoch();
    // 先请它收尾，再从表里摘掉——顺序不能反：`shutdown` 会等进程退出。
    let _ = supervisor
        .call(flick_plugin_protocol::HostCall::Deactivate(()))
        .await;
    {
        let mut table = supervisors.lock().await;
        if table
            .get(&plugin_id)
            .is_some_and(|current| current.epoch() == epoch)
        {
            table.remove(&plugin_id);
        }
    }
    idle_timeouts.lock().await.remove(&plugin_id);
    tracing::info!(%plugin_id, epoch, "插件闲置到期，收掉进程");
    // 表里、收帧任务、调用方手里的 `Arc` 掉光时 `PluginSupervisor` 才被 drop，
    // `kill_on_drop` 负责收掉子进程——这里只管把最后一份引用放掉。
    drop(supervisor);
}

/// 谁在画这扇窗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOwner {
    /// 插件进程自己开窗口。
    PluginProcess,
    /// 宿主外壳开窗口。
    Host,
}

impl WindowOwner {
    /// 按 [`SurfaceOpen::rendered_by_plugin`] 判断。
    pub fn of(open: &SurfaceOpen) -> Self {
        if open.rendered_by_plugin {
            Self::PluginProcess
        } else {
            Self::Host
        }
    }
}

/// 开窗时随 `OpenWindow` 一起过去的宿主侧上下文。
///
/// 主题与样式每帧都可能变（用户切主题），所以不存进 [`PluginWindows`]，由调用
/// 方每次开窗时现取。
#[derive(Debug, Clone)]
pub struct HostChrome {
    /// 当前主题快照。
    pub theme: ThemeSnapshot,
    /// 窗口控制按钮风格。
    pub window_controls: WindowControlStyle,
}

impl Default for HostChrome {
    fn default() -> Self {
        Self {
            theme: ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark),
            window_controls: WindowControlStyle::default(),
        }
    }
}

/// 进程外插件的窗口总管。
///
/// 只持有**还活着**的那些插件进程；插件崩了会在下次投递时由 supervisor 报
/// 断连，不用心跳。
pub struct PluginWindows {
    supervisors: Arc<Mutex<HashMap<String, Arc<PluginSupervisor>>>>,
    /// 每个会话归哪个插件，用来把「关窗」找回到正确的进程。
    owners: Arc<Mutex<HashMap<SurfaceSessionId, String>>>,
    /// 想接插件回帧的一方排队登记；收帧任务每读一帧就现取一次。
    ///
    /// 按 `Arc` 共享而不是让任务拷一份快照：`add` 与 `subscribe` 的先后由
    /// 启动流程决定，拷快照的话后登记的那一方永远收不到帧。
    listeners: Arc<Mutex<Vec<mpsc::UnboundedSender<PluginMessage>>>>,
    /// 各插件在 `Hello` 里自报的 Surface 元数据。
    ///
    /// 进程外插件的 Surface 清单只活在那个进程的注册表里，宿主手里没有代码可
    /// 问；不把它记下来，`--surface <plugin>/<surface>` 就解析不到任何条目。
    declared: Mutex<HashMap<String, Vec<(String, NativeSurfaceMeta)>>>,
    /// 各插件在 `Hello` 里自报的闲置时长。
    ///
    /// 只记，不收：收进程还要「最后一个窗口什么时候关的」「有没有在跑动作」
    /// 这些宿主侧状态，等到真做回收时再一起看。现在先把值收进表里，回收
    /// 那一步实现时就有东西可依。
    idle_timeouts: Arc<Mutex<HashMap<String, std::time::Duration>>>,
    /// 怎么拉起进程；`None` = 这张表只接现成的进程（测试里就是这样）。
    spawner: Option<Spawner>,
    /// 已经发出去、还在等结果的动作调用：调用号 → 结果去处。
    ///
    /// 进程外插件的动作跑在它自己的进程里，宿主这边只留一个等待位。插件退出、
    /// 连接断开时要把表里给这个插件的等待位全部叫醒，否则发起调用的那一侧
    /// 会一直挂到自己的截止时间。
    pending_actions: Arc<Mutex<HashMap<u64, PendingAction>>>,
    /// 正在跑动作的插件 id。
    ///
    /// 回收/关停之前要看一眼：一个正在干活的长动作被闲置回收截断，用户看到的是
    /// 「点了没反应」。值是该插件在跑的动作数——同一个动作可以并发，`HashSet`
    /// 在这里会漏记。
    busy: Arc<Mutex<HashMap<String, usize>>>,
    /// 新拉起一个插件进程时，`HostBoot` 怎么拼。
    ///
    /// 主题、设置快照、宿主信息都要等守护进程起来之后才有值，进程表却要更早
    /// 建（宿主的动作调用随时可能进来）。所以这里存的是**将来才执行**的拼装
    /// 逻辑，真正拉起那一刻才调。
    boot_materials: Mutex<Option<Box<dyn Fn(&str) -> flick_plugin_protocol::HostBoot + Send + Sync>>>,
}

/// 一次远程动作调用正在等的东西。
struct PendingAction {
    plugin_id: String,
    sender: tokio::sync::oneshot::Sender<Result<flick_plugin::ActionOutcome, String>>,
}


impl Default for PluginWindows {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginWindows {
    /// 建一张空的进程表。往外壳投事件由调用方自己持出口
    /// （守护进程里是 [`DaemonIpcDispatcher::on_plugin_message`]）。
    pub fn new() -> Self {
        Self {
            supervisors: Arc::new(Mutex::new(HashMap::new())),
            owners: Arc::new(Mutex::new(HashMap::new())),
            listeners: Arc::new(Mutex::new(Vec::new())),
            declared: Mutex::new(HashMap::new()),
            idle_timeouts: Arc::new(Mutex::new(HashMap::new())),
            spawner: None,
            pending_actions: Arc::new(Mutex::new(HashMap::new())),
            busy: Arc::new(Mutex::new(HashMap::new())),
            boot_materials: Mutex::new(None),
        }
    }

    /// 装上一个拉起方，之后 [`Self::ensure_running`] 才拉得动进程。
    pub fn with_spawner(mut self, spawner: Spawner) -> Self {
        self.spawner = Some(spawner);
        self
    }

    /// 登记「第一次拉起某个插件时，`HostBoot` 怎么拼」。
    ///
    /// 主题、设置快照、宿主信息都要等守护进程起来之后才有值，进程表却要更早
    /// 建（宿主的动作调用随时可能进来）。所以这里存的是一段**将来才执行**的
    /// 拼装逻辑，真正拉起那一刻才调它。
    pub fn with_boot_materials<F>(mut self, build: F) -> Self
    where
        F: Fn(&str) -> flick_plugin_protocol::HostBoot + Send + Sync + 'static,
    {
        self.boot_materials = Mutex::new(Some(Box::new(build)));
        self
    }

    /// 某个插件此刻有没有动作在跑。
    pub async fn is_busy(&self, plugin_id: &str) -> bool {
        self.busy
            .lock()
            .await
            .get(plugin_id)
            .is_some_and(|count| *count > 0)
    }

    /// 记一笔「这个插件开始/结束一段动作」。
    async fn mark_busy(&self, plugin_id: &str, delta: isize) {
        self.shared().mark_busy(plugin_id, delta).await;
    }

    /// 这张表里收帧任务与发起调用两侧共用的那几本账。
    fn shared(&self) -> SharedState {
        SharedState {
            pending_actions: Arc::clone(&self.pending_actions),
            busy: Arc::clone(&self.busy),
        }
    }

    /// 把一次动作调用送到插件自己的进程里，等结果回来。
    ///
    /// 进程不在就先拉起来；拉起来的新进程还没激活，宿主趁这一次把 `HostBoot`
    /// 交给它——不交的话插件拿不到设置与目录，动作一跑就会读空。
    pub async fn run_remote_action(
        &self,
        plugin_id: &str,
        action_id: &str,
        input: flick_plugin::ActionInput,
        cancellation: Arc<dyn flick_plugin::Cancellation>,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError> {
        // 先看它本来在不在：不在就要拉起，而拉起来的进程没激活过，得补一份
        // `HostBoot`（设置、主题、目录都在里面），否则动作一跑就读到空上下文。
        let was_running = self.supervisor(plugin_id).await.is_some();
        tracing::info!(%plugin_id, %action_id, was_running, "把动作送进插件进程");
        let supervisor = match self.ensure_running(plugin_id).await {
            Ok(supervisor) => supervisor,
            Err(message) => {
                return Err(flick_plugin::ActionError::Unavailable { reason: message });
            }
        };
        if !was_running {
            self.boot_if_ready(plugin_id).await;
        }

        let input = serde_json::to_value(&input).map_err(|error| {
            flick_plugin::ActionError::InvalidInput {
                message: format!("动作输入转不成 JSON：{error}"),
            }
        })?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let seq = {
            let mut pending = self.pending_actions.lock().await;
            let seq = self.next_action_seq().await;
            pending.insert(
                seq,
                PendingAction {
                    plugin_id: plugin_id.to_string(),
                    sender: tx,
                },
            );
            seq
        };
        self.mark_busy(plugin_id, 1).await;
        let message = HostMessage::Call {
            seq,
            session_id: None,
            call: flick_plugin_protocol::HostCall::RunAction {
                action: action_id.to_string(),
                input: Some(input),
                // 同一条调用号兼作流号：插件推的增量带着它回来，宿主一眼就能
                // 把它挂回这次调用（外壳那边只用来分辨「属于哪一次」）。
                stream: seq,
            },
        };
        if let Err(error) = supervisor.send(&message).await {
            self.pending_actions.lock().await.remove(&seq);
            self.mark_busy(plugin_id, -1).await;
            return Err(flick_plugin::ActionError::Unavailable {
                reason: format!("动作请求没送出去：{error}"),
            });
        }
        tracing::info!(%plugin_id, %action_id, seq, "动作请求已写进连接，等回话");

        // 运行时已经把截止时间与取消包在外面了，这里只负责在「撤销」时放手：
        // 结果晚到会被收帧发现没人要，丢掉就是。
        let outcome = tokio::select! {
            received = rx => received,
            _ = cancellation.cancelled() => {
                self.pending_actions.lock().await.remove(&seq);
                self.mark_busy(plugin_id, -1).await;
                return Err(flick_plugin::ActionError::Cancelled);
            }
        };
        match outcome {
            Ok(Ok(outcome)) => {
                tracing::info!(%plugin_id, %action_id, seq, ?outcome, "插件进程回了动作结果");
                Ok(outcome)
            }
            Ok(Err(message)) => Err(flick_plugin::ActionError::Internal { message }),
            // 等待位被丢弃：进程表那边已经明确说过了原因（进程退出等）。
            Err(_) => Err(flick_plugin::ActionError::Unavailable {
                reason: "插件进程没能给出结果".to_string(),
            }),
        }
    }

    /// 给一个刚拉起来的插件补一次 `HostBoot`。
    ///
    /// 拼不出来（守护进程还没到「设置就绪」那一步）就跳过：那时也不该有动作
    /// 调用进来，真进来了插件会拿到一份空上下文，比阻塞住好排查。
    async fn boot_if_ready(&self, plugin_id: &str) {
        let build = {
            let guard = self.boot_materials.lock().await;
            guard.as_ref().map(|build| {
                let plugin_id = plugin_id.to_string();
                build(&plugin_id)
            })
        };
        if let Some(boot) = build {
            self.activate(plugin_id, boot).await;
        }
    }

    /// 领一个动作调用号。
    async fn next_action_seq(&self) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// 订阅所有插件进程发回来的消息。
    ///
    /// 只登记出口，不开任务：进程是后来才拉起的，开的时候一并接上已有的订阅。
    pub async fn subscribe(&self, sink: mpsc::UnboundedSender<PluginMessage>) {
        self.listeners.lock().await.push(sink);
    }

    /// 登记一个已经握手的插件进程。
    ///
    /// `Hello` 在握手时已经被 supervisor 读掉（它要用首帧校验 id），所以
    /// Surface 元数据随 `supervisor` 一起进来，这里顺手记下——否则
    /// `<plugin_id>/<surface_id>` 在宿主侧无从解析。
    pub async fn add(&self, supervisor: PluginSupervisor) {
        let plugin_id = supervisor.plugin_id().to_string();
        self.declare_surfaces(&plugin_id, supervisor.surfaces().to_vec())
            .await;
        if let Some(timeout) = supervisor.idle_timeout() {
            self.idle_timeouts
                .lock()
                .await
                .insert(plugin_id.clone(), timeout);
        }
        let supervisor = Arc::new(supervisor);
        self.supervisors
            .lock()
            .await
            .insert(plugin_id.clone(), Arc::clone(&supervisor));
        let epoch = supervisor.epoch();
        let table = Arc::clone(&self.supervisors);
        let listeners = Arc::clone(&self.listeners);
        let forget_id = plugin_id.clone();
        let shared = SharedState {
            pending_actions: Arc::clone(&self.pending_actions),
            busy: Arc::clone(&self.busy),
        };
        tokio::spawn(async move {
            // 收帧循环必须无条件开着，哪怕这一刻还没有订阅方。
            //
            // 订阅方是在启动流程后面才登记的（`subscribe`），而进程可能更早
            // 拉起；原先是「没有订阅方就不读」，于是这段时间里插件发的一切
            // 都躺在 socket 缓冲区里没人收——动作调用正是这样：`ensure_running`
            // 起的进程收帧循环立刻退出，宿主却已经把请求写进了连接，回话永远
            // 没人读，界面就一直停在「正在执行…」直到截止。
            //
            // 没有订阅方时读到的东西没有人要，投递出去自然被丢弃；
            // `pending_actions` 与 `calls` 两张表在 `listeners` 之前处理，
            // 所以「回话」永远不会因为「暂时没人订阅」而丢。
            //
            // 订阅方要现取而不是开机时拷一份快照：`add` 与 `subscribe` 谁先
            // 谁后取决于启动流程，拷一份的话后登记的那条出口永远收不到帧。
            read_frames(
                plugin_id,
                epoch,
                Arc::clone(&supervisor),
                shared.clone(),
                Arc::clone(&listeners),
            )
            .await;
            // 收帧循环退出 = 这条连接没了。表里若是**这一份**就摘掉；换成
            // 了更新的进程（epoch 变了）就不动——那是别人刚接上去的。
            let mut table = table.lock().await;
            if table.get(&forget_id).is_some_and(|current| current.epoch() == epoch) {
                table.remove(&forget_id);
            }
            drop(table);
            // 没有订阅者时收帧循环根本没跑，这里的兜底不能省。
            shared.fail_actions(&forget_id, "插件进程已退出").await;
        });
    }

    /// 拿到某个插件的进程。
    pub async fn supervisor(&self, plugin_id: &str) -> Option<Arc<PluginSupervisor>> {
        self.supervisors.lock().await.get(plugin_id).cloned()
    }

    /// 确保插件有一个活着的进程：没有就拉起一个。
    ///
    /// 三种情况会走到这里：清单写了 `startup = Lazy` 而用户第一次用到它、进程
    /// 崩了、进程被闲置收掉了。拉起失败原样返回原因：调用方要知道「打不开」
    /// 是因为插件坏了，而不是因为它没在跑。
    pub async fn ensure_running(&self, plugin_id: &str) -> Result<Arc<PluginSupervisor>, String> {
        if let Some(supervisor) = self.supervisor(plugin_id).await {
            return Ok(supervisor);
        }
        let Some(spawner) = self.spawner.clone() else {
            return Err(format!("插件 {plugin_id} 没有在运行"));
        };
        let supervisor = spawner
            .spawn(plugin_id, flick_plugin_ipc::SpawnReason::FirstUse)
            .await?;
        self.add(supervisor).await;
        let Some(supervisor) = self.supervisor(plugin_id).await else {
            return Err(format!("插件 {plugin_id} 拉起后立刻消失"));
        };
        Ok(supervisor)
    }

    /// 拿到发出某个调用号的那份进程。
    ///
    /// 回话要找的是**提问的人**：插件崩过又被拉起时，按 id 现查拿到的是新进程，
    /// 把旧进程的答案塞给它就是串话。`epoch` 对不上就说明那份进程已经没了。
    pub async fn supervisor_of_epoch(
        &self,
        plugin_id: &str,
        epoch: u64,
    ) -> Option<Arc<PluginSupervisor>> {
        let table = self.supervisors.lock().await;
        let supervisor = table.get(plugin_id)?;
        (supervisor.epoch() == epoch).then(|| Arc::clone(supervisor))
    }

    /// 把主题与窗口控制风格推给所有进程外插件。
    ///
    /// 进程内插件的主题由运行时在本地传下去；进程外插件只有这条推送一条路。
    /// 没在跑的插件直接跳过——它下次被拉起时 `Activate` 会带上最新的一份。
    ///
    /// 发完不等应答：主题不是命令，插件在帧循环上现取一次即可。真等会让用户
    /// 切主题的界面卡在一个慢插件上。
    pub async fn push_chrome(&self, theme: ThemeSnapshot, window_controls: WindowControlStyle) {
        let supervisors: Vec<Arc<PluginSupervisor>> =
            { self.supervisors.lock().await.values().cloned().collect() };
        for supervisor in supervisors {
            let message = HostMessage::SetTheme {
                theme: theme.clone(),
                window_controls,
            };
            if let Err(error) = supervisor.send(&message).await {
                tracing::debug!(
                    plugin_id = supervisor.plugin_id(),
                    %error,
                    "主题推送没送出去，插件可能已退出"
                );
            }
        }
    }

    /// 按 epoch 反查是哪个插件的进程。
    ///
    /// 与 [`Self::supervisor_of_epoch`] 反过来用：那边知道 id 找进程，这边知道
    /// 进程找 id。用在「插件问关于我自己的事、但调用参数里没有 id」的场合
    /// （主题、宿主信息、分配到的目录）。
    pub fn plugin_id_of_epoch(&self, epoch: u64) -> Option<String> {
        // `supervisors` 是同步锁还是异步锁在这里无所谓：这条路径在插件发来的
        // 帧里，本来就不在 `async` 上下文里。
        let table = self.supervisors.try_lock().ok()?;
        table
            .iter()
            .find(|(_, supervisor)| supervisor.epoch() == epoch)
            .map(|(plugin_id, _)| plugin_id.clone())
    }

    /// 已经连着、还活着的插件 id。
    ///
    /// 快照而不是引用：调用方拿它去遍历时不用一直握着表锁。
    pub async fn supervisors(&self) -> Vec<String> {
        self.supervisors.lock().await.keys().cloned().collect()
    }

    /// 某个插件自报的闲置时长；`None` = 它没要求被回收。
    pub async fn idle_timeout(&self, plugin_id: &str) -> Option<std::time::Duration> {
        self.idle_timeouts.lock().await.get(plugin_id).copied()
    }

    /// 请插件进程激活自己。
    ///
    /// `settings` 由调用方从设置服务现取：激活的上下文里必须有该命名空间的
    /// 快照，宿主这边知道去哪拿，插件那边不知道。
    ///
    /// 插件没在跑时静默成功——激活是对**进程**说的话，没有进程就没有要激活
    /// 的东西，这不是错误。
    pub async fn activate(&self, plugin_id: &str, boot: flick_plugin_protocol::HostBoot) {
        let Some(supervisor) = self.supervisor(plugin_id).await else {
            return;
        };
        let message = HostMessage::Call {
            seq: 0,
            session_id: None,
            call: flick_plugin_protocol::HostCall::Activate { boot },
        };
        if let Err(error) = supervisor.send(&message).await {
            tracing::debug!(%plugin_id, %error, "激活请求没送出去，插件可能已退出");
        }
    }

    /// 请插件进程停用自己（收尾、落盘）。
    ///
    /// 收进程之前调，两种原因都走这里：宿主退出、或者将来判定闲置回收。
    /// 与 `activate` 一样，没在跑就静默成功。
    ///
    /// 等插件的回话：那条回话就是「我已经收好尾了」。等不到（超时、断连）
    /// 就直接往下走——用户点了退出，不能一直等一个卡住的插件。
    pub async fn deactivate(&self, plugin_id: &str) {
        let Some(supervisor) = self.supervisor(plugin_id).await else {
            return;
        };
        match supervisor
            .call(flick_plugin_protocol::HostCall::Deactivate(()))
            .await
        {
            Some(Ok(())) => tracing::debug!(%plugin_id, "插件已确认收尾"),
            Some(Err(error)) => {
                tracing::warn!(%plugin_id, %error, "插件报告收尾失败，仍然继续关停")
            }
            None => tracing::warn!(%plugin_id, "插件没有在时限内确认收尾，继续关停"),
        }
    }

    /// 记下某个插件在 `Hello` 里自报的 Surface 元数据。
    ///
    /// 宿主侧没有进程外插件的视图代码，Surface 清单只能由插件自己交代。重复
    /// 登记（插件重连）以最后一次为准：同一个 id 对应同一份代码，不会有第二种
    /// 答案，留旧值只会让目录显示过时的标题。
    pub async fn declare_surfaces(
        &self,
        plugin_id: &str,
        surfaces: impl IntoIterator<Item = (String, NativeSurfaceMeta)>,
    ) {
        let mut declared = self.declared.lock().await;
        // 插件可能把元数据里的 plugin_id 写错：这里一律以它自报的 id 为准，
        // 免得一份清单把条目挂到别的插件名下。
        declared.insert(
            plugin_id.to_string(),
            surfaces.into_iter().collect::<Vec<_>>(),
        );
    }

    /// 所有插件自报的 Surface 元数据，按 `(plugin_id, surface_id, meta)` 排出。
    ///
    /// 运行时只吃这一种形状（`set_native_surface_metadata`），所以在这里拼好。
    pub async fn declared_surfaces(&self) -> Vec<(String, String, NativeSurfaceMeta)> {
        self.declared
            .lock()
            .await
            .iter()
            .flat_map(|(plugin_id, surfaces)| {
                surfaces
                    .iter()
                    .map(move |(surface_id, meta)| (plugin_id.clone(), surface_id.clone(), meta.clone()))
            })
            .collect()
    }

    /// 收掉所有插件进程。
    ///
    /// 退出时先关插件的窗口再关宿主的：反过来插件会看到「宿主没了」而走异常
    /// 路径，日志里全是无意义的断连。
    pub async fn shutdown_all(self: &Arc<Self>) {
        let drained: Vec<Arc<PluginSupervisor>> = self
            .supervisors
            .lock()
            .await
            .drain()
            .map(|(_, s)| s)
            .collect();
        for supervisor in drained {
            // 宽限期到了还有动作在跑也一样收：退出是用户的决定，一个卡住的长
            // 动作不该让他盯着「退出中」。结果会随进程一起丢掉，记一笔日志。
            let plugin_id = supervisor.plugin_id().to_string();
            if self.is_busy(&plugin_id).await {
                tracing::warn!(%plugin_id, "退出时仍有动作在跑，结果不会送达");
            }
            // `PluginSupervisor::shutdown` 吃所有权，`Arc` 只剩这一份引用时才能拆出来。
            match Arc::try_unwrap(supervisor) {
                Ok(owned) => {
                    owned.shutdown().await;
                }
                Err(shared) => {
                    tracing::warn!(plugin_id = %shared.plugin_id(), "插件进程仍被引用，跳过优雅退出");
                }
            }
        }
    }

    /// 请插件进程开一扇窗。
    ///
    /// 插件没在跑时直接报错并告诉用户，而不是假装开过了：窗口归插件画，
    /// 宿主没有任何办法替它画一扇出来。
    pub async fn open(
        &self,
        open: &SurfaceOpen,
        chrome: &HostChrome,
        surface_style: SurfaceStyle,
    ) -> Result<(), String> {
        let Some(plugin_id) = open.plugin_id.clone() else {
            return Err("Surface 没有归属插件".into());
        };
        // 没在跑就拉起一个：用户点了一样东西，这时说「插件没在运行」等于让他
        // 自己去重启守护进程。Lazy 插件、崩掉的、被闲置收掉的全走这条路。
        let supervisor = self.ensure_running(&plugin_id).await?;
        if self.spawner.is_some() {
            // 新进程手里的 Surface 清单可能和上次不同（升级过），把它的自述
            // 补进运行时——不然目录里还挂着旧标题。
            self.declare_surfaces(&plugin_id, supervisor.surfaces().to_vec())
                .await;
        }
        let session_id = open.session_id;
        self.owners
            .lock()
            .await
            .insert(session_id, plugin_id.clone());
        // 标题归宿主定：插件自报的元数据里有一份，宿主这边可能按设置改过，
        // 所以以宿主那份为准，缺了才用插件声明的。
        let title = Some(
            self.title_of(&plugin_id, &open.surface_id)
                .await
                .unwrap_or_else(|| open.surface_id.clone()),
        );
        let message = HostMessage::OpenWindow {
            session_id,
            needs_search: open.needs_search,
            surface: open.surface_id.clone(),
            params: open.params.clone(),
            theme: chrome.theme.clone(),
            style: surface_style,
            window_controls: chrome.window_controls,
            footer: open.footer,
            title,
        };
        match supervisor.open_window(message).await {
            Ok(flick_plugin_ipc::PluginWindowReply::Opened) => Ok(()),
            Ok(flick_plugin_ipc::PluginWindowReply::Disconnected) => {
                Err(format!("插件 {plugin_id} 的进程已经不在了"))
            }
            // 插件自己报告开不出来（例如 Surface id 对不上）：原因原样转给用户。
            Ok(flick_plugin_ipc::PluginWindowReply::Failed(reason)) => {
                Err(format!("插件 {plugin_id} 没打开窗口：{reason}"))
            }
            Err(error) => Err(format!("插件 {plugin_id} 写不进去：{error}")),
        }
    }

    /// 某件 Surface 的展示标题，取自握手时报上来的元数据。
    async fn title_of(&self, plugin_id: &str, surface_id: &str) -> Option<String> {
        self.declared
            .lock()
            .await
            .get(plugin_id)?
            .iter()
            .find(|(id, _)| id == surface_id)
            .map(|(_, meta)| meta.title.clone())
    }

    /// 让插件关掉某个会话的窗口。
    ///
    /// 会话已经结束，窗口留着没有意义——用户关掉面板后屏幕上还剩一个插件
    /// 窗口，比什么都难解释。
    /// 这条插件调用该由谁来答。
    ///
    /// 设置这类调用由插件自己发起，消息里已经写了插件 id，直接用；将来若出现
    /// 不带 id 的调用，再按 `owners` 从会话反查。
    pub async fn close(&self, session_id: SurfaceSessionId) {
        let Some(plugin_id) = self.owners.lock().await.remove(&session_id) else {
            return;
        };
        if let Some(supervisor) = self.supervisor(&plugin_id).await {
            supervisor.close_window(session_id);
        }
        // 最后一个窗关了才开始计闲置：窗口开着说明用户正看着它，那不算闲置。
        self.schedule_reclaim(&plugin_id, session_id).await;
    }

    /// 这个插件还开着几扇窗。
    async fn open_sessions(&self, plugin_id: &str) -> usize {
        self.owners
            .lock()
            .await
            .values()
            .filter(|owner| *owner == plugin_id)
            .count()
    }

    /// 关完最后一个窗之后排一次回收。
    ///
    /// `session` 是刚刚关掉的那个会话：`close` 先把所有权摘掉再调用，从表反查
    /// 「还剩几扇」时它已经不在了，所以要把「还剩 0 扇」当成正常情况。
    async fn schedule_reclaim(&self, plugin_id: &str, session: SurfaceSessionId) {
        if self.open_sessions(plugin_id).await > 0 {
            return;
        }
        let _ = session;
        let Some(timeout) = self.idle_timeout(plugin_id).await else {
            return;
        };
        let plugin_id = plugin_id.to_string();
        let owners = Arc::clone(&self.owners);
        let supervisors = Arc::clone(&self.supervisors);
        let idle_timeouts = Arc::clone(&self.idle_timeouts);
        let busy = Arc::clone(&self.busy);
        tracing::debug!(%plugin_id, ?timeout, "关完最后一个窗口，开始计闲置");
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            reclaim_if_idle(owners, supervisors, idle_timeouts, busy, plugin_id).await;
        });
    }



    /// 插件从连接上发回来的一条消息。
    ///
    /// 返回 `Some` 表示这条消息是宿主需要接手的（目前只有尺寸请求）；其余
    /// （底栏、导航、回执）各走各的路，这里返回 `None` 让人别重复处理。
    pub fn translate(&self, message: &flick_plugin_ipc::PluginMessage) -> Option<HostToUi> {
        let flick_plugin_ipc::PluginMessage::Request {
            session_id,
            request,
        } = message
        else {
            return None;
        };
        use flick_plugin_protocol::HostCall;
        match request {
            PluginRequest::Resize { min, max } => {
                // 两个方向都得声明才有确定尺寸；只给一侧时交给外壳自己夹。
                let size = match (min.as_ref(), max.as_ref()) {
                    (Some(min), Some(max)) if min == max => Some(*min),
                    _ => None,
                };
                Some(HostToUi::SurfaceResized {
                    session_id: *session_id,
                    size,
                })
            }
            // 插件在自己的 Surface 之间切换：宿主这边要开新会话、收旧会话，
            // 交给 UI 泵去办（`UiToHost::Surface` 那条路太窄，走不动）。
            PluginRequest::Call {
                call: HostCall::SelfSurface { surface_id, params },
                ..
            } => Some(HostToUi::SelfSurfaceRequested {
                session_id: *session_id,
                surface_id: surface_id.clone(),
                params: params.clone(),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::PluginKind;

    fn open(rendered_by_plugin: bool, session_id: SurfaceSessionId) -> SurfaceOpen {
        SurfaceOpen {
            surface_id: "page".into(),
            session_id,
            needs_search: false,
            plugin_id: Some("demo".into()),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            rendered_by_plugin,
            geometry: None,
            footer: false,
        }
    }

    /// 谁画窗只看 `rendered_by_plugin`：宿主包里没有进程外插件的视图。
    #[test]
    fn owner_follows_the_rendering_flag() {
        let session = SurfaceSessionId::new();
        assert_eq!(
            WindowOwner::of(&open(true, session)),
            WindowOwner::PluginProcess
        );
        assert_eq!(WindowOwner::of(&open(false, session)), WindowOwner::Host);
    }

    /// 尺寸请求原样转给外壳；宿主不替插件改这个数。
    #[test]
    fn resize_is_forwarded() {
        let windows = PluginWindows::new();
        let session = SurfaceSessionId::new();
        let event = windows
            .translate(&flick_plugin_ipc::PluginMessage::Request {
                session_id: session,
                request: PluginRequest::Resize {
                    min: Some((640.0, 480.0)),
                    max: Some((640.0, 480.0)),
                },
            })
            .expect("应当转成宿主事件");
        assert_eq!(
            event,
            HostToUi::SurfaceResized {
                session_id: session,
                size: Some((640.0, 480.0))
            }
        );
    }

    /// 只给了一侧约束时没有确定尺寸，交给外壳按当前值处理。
    #[test]
    fn open_ended_resize_carries_no_size() {
        let windows = PluginWindows::new();
        let session = SurfaceSessionId::new();
        let event = windows
            .translate(&flick_plugin_ipc::PluginMessage::Request {
                session_id: session,
                request: PluginRequest::Resize {
                    min: Some((640.0, 480.0)),
                    max: None,
                },
            })
            .expect("仍要通知外壳");
        assert_eq!(
            event,
            HostToUi::SurfaceResized {
                session_id: session,
                size: None
            }
        );
    }

    /// 其它窗口请求（关、跳转、提示）不在这里处理。
    #[test]
    fn unrelated_requests_are_left_alone() {
        let windows = PluginWindows::new();
        assert!(
            windows
                .translate(&flick_plugin_ipc::PluginMessage::Request {
                    session_id: SurfaceSessionId::new(),
                    request: PluginRequest::CloseWindow,
                })
                .is_none()
        );
        assert!(
            windows
                .translate(&flick_plugin_ipc::PluginMessage::Invalidate(()))
                .is_none()
        );
    }

    /// 没在跑的插件：开窗直接报错，不去凭空造一个 supervisor。
    #[tokio::test]
    async fn opening_a_plugin_that_is_not_running_reports_it() {
        let windows = PluginWindows::new();
        let error = windows
            .open(
                &open(true, SurfaceSessionId::new()),
                &HostChrome::default(),
                SurfaceStyle::default(),
            )
            .await
            .expect_err("应当报错");
        assert!(error.contains("demo"), "错误里要点名插件：{error}");
        assert!(
            PluginKind::SubProcess.renders_in_plugin_process(),
            "这个用例的前提是进程外插件由自己画窗"
        );
    }

    /// 空表时也查得到空，不 panic。
    #[tokio::test]
    async fn a_fresh_table_has_no_processes() {
        let windows = PluginWindows::new();
        assert!(windows.supervisor("demo").await.is_none());
        assert!(windows.declared_surfaces().await.is_empty());
    }

    fn meta(title: &str) -> flick_domain::NativeSurfaceMeta {
        flick_domain::NativeSurfaceMeta {
            title: title.into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            settings_surface: false,
            footer: false,
        }
    }

    /// `Hello` 里的清单要能原样交出去：运行时靠它把 `<plugin>/<surface>`
    /// 解析成可打开的条目，缺了它进程外插件的 Surface 在宿主侧就是查无此项。
    #[tokio::test]
    async fn declared_surfaces_are_handed_out_flat() {
        let windows = PluginWindows::new();
        windows
            .declare_surfaces(
                "demo",
                vec![("page".to_string(), meta("页面")), ("other".into(), meta("另一页"))],
            )
            .await;
        let mut declared = windows.declared_surfaces().await;
        declared.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(declared.len(), 2);
        assert_eq!(declared[0].0, "demo");
        assert_eq!(declared[0].1, "other");
        assert_eq!(declared[1].2.title, "页面");
    }

    /// 插件重连会再报一次清单：以最后一次为准，不留旧标题。
    #[tokio::test]
    async fn a_second_hello_replaces_the_first() {
        let windows = PluginWindows::new();
        windows
            .declare_surfaces("demo", vec![("page".to_string(), meta("旧标题"))])
            .await;
        windows
            .declare_surfaces("demo", vec![("page".to_string(), meta("新标题"))])
            .await;
        let declared = windows.declared_surfaces().await;
        assert_eq!(declared.len(), 1, "同名 Surface 不该留下两条");
        assert_eq!(declared[0].2.title, "新标题");
    }
}
