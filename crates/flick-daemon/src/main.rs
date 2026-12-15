//! flick-daemon：组合根目录和入口点。

mod bootstrap;
mod epochs;
mod headless;
mod home;
mod lifecycle;
mod platform;
mod plugin_windows;
mod theme;

use clap::Parser;
use flick_domain::HomeTab;
use flick_platform::PluginPlatformFacade;
// 进程外插件的注册（扫描安装根、按清单登记）收在 flick-runtime 的
// `plugins::sub_process`，宿主只做调用编排。
use flick_runtime::plugins::sub_process;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "flick-daemon", about = "Flick launcher daemon")]
struct Args {
    #[arg(long)]
    foreground: bool,
    #[arg(long)]
    headless: bool,
    #[arg(long)]
    socket: Option<PathBuf>,
}

fn socket_path(
    custom: Option<PathBuf>,
    mode: lifecycle::SocketMode,
) -> Result<PathBuf, lifecycle::SocketPathError> {
    lifecycle::resolve_socket_path(custom, mode, |key| std::env::var(key).ok())
}

/// 日志时间：本地的年月日时分秒 + 三位毫秒，用空格隔开。
///
/// `tracing_subscriber` 自带的 `ChronoLocal`/`LocalTime` 打出来是 RFC3339，
/// 末尾还挂着时区与九位纳秒——盯日志找人要的是「几点几分几秒出的这件事」，
/// 不是可解析的时间戳。这里自己格式一次。
///
/// 时区偏移在进程启动时取一次：跨时区改系统设置的场合，日志里换个号继续，
/// 不影响「同一段时间内的先后顺序」这一主要用途。
fn local_timer() -> LocalTimeFormatter {
    LocalTimeFormatter
}

/// 见 [`local_timer`]。
struct LocalTimeFormatter;

impl tracing_subscriber::fmt::time::FormatTime for LocalTimeFormatter {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        // 取不到本地时区就退回 UTC：宁可时间偏几小时，也不能因为这件事丢日志。
        let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        // `time` 的宏默认不填毫秒以外的位数，所以这里自己算。
        let millis = now.millisecond();
        let (y, mo, d) = (now.year(), u8::from(now.month()), now.day());
        let (h, mi, s) = (now.hour(), now.minute(), now.second());
        write!(w, "{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{millis:03}")
    }
}

fn main() {
    use std::sync::Arc;

    let intents = Arc::new(platform::DeferredIntentSink::new());
    let platform = platform::platform(intents.clone());
    let gpu_selection = platform.gpu.apply_gpu_selection();

    // 时间打成本地的年月日时分秒毫秒：排查问题时人眼要对的是「几点几分出的
    // 事」，RFC3339 的 UTC 串还得自己换一回时区。
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_timer(local_timer())
        .init();

    tracing::info!(
        vendor = ?gpu_selection.vendor,
        source = ?gpu_selection.source,
        applied = gpu_selection.applied,
        notes = ?gpu_selection.notes,
        "gpu driver selection"
    );

    let args = Args::parse();
    let path = match socket_path(
        args.socket,
        if args.headless {
            lifecycle::SocketMode::Headless
        } else {
            lifecycle::SocketMode::Graphical
        },
    ) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Error: {error}");
            process::exit(2);
        }
    };

    if args.headless {
        let rt = tokio::runtime::Runtime::new().expect("failed to create runtime");
        match rt.block_on(bootstrap::run_headless(
            path,
            platform.host_info.clone(),
            platform.notifier.clone(),
        )) {
            Ok(()) => process::exit(0),
            Err(message) => {
                eprintln!("Error: {message}");
                process::exit(1);
            }
        }
    } else {
        match run_graphical(path, platform, intents) {
            Ok(()) => process::exit(0),
            Err(msg) => {
                eprintln!("Error: {msg}");
                process::exit(1);
            }
        }
    }
}

/// 托盘事件在 daemon 侧的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayAction {
    /// 唤起搜索面板。
    ShowPanel,
    /// 唤起面板并切到主页的指定页签。
    ShowHome(HomeTab),
    /// 请求退出 daemon。
    Shutdown,
}

/// 把托盘事件映射成 daemon 动作（纯函数，便于单测）。
fn tray_action(event: flick_platform::tray::TrayEvent) -> TrayAction {
    use flick_platform::tray::TrayEvent;
    match event {
        TrayEvent::Activate => TrayAction::ShowPanel,
        TrayEvent::Quit => TrayAction::Shutdown,
        TrayEvent::Home => TrayAction::ShowHome(HomeTab::Overview),
        TrayEvent::Settings => TrayAction::ShowHome(HomeTab::Preferences),
        TrayEvent::About => TrayAction::ShowHome(HomeTab::About),
    }
}

fn run_graphical(
    socket_path: PathBuf,
    platform: Arc<flick_platform::Platform>,
    intents: Arc<platform::DeferredIntentSink>,
) -> Result<(), String> {
    // 后台线程会 move 走 `platform`；提前克隆本函数仍需使用的能力。
    let screen = Arc::clone(&platform.screen);
    use crate::lifecycle::{DaemonLifecycle, ShutdownReason};
    use flick_application::coordinator::ApplicationCoordinator;
    use flick_application::ports::RuntimePort;
    use flick_domain::*;
    use flick_platform::shortcut::ShortcutService;
    use flick_runtime::ActionRuntime;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::signal::unix::{SignalKind, signal};
    use tokio::sync::mpsc;

    /// 启动时把 toggle-search 快捷键同步到 Portal（system-first：系统已注册优先），
    /// 并把系统实际值镜像回设置库。可用 FLICK_DISABLE_AUTO_BIND=1 关闭。
    fn spawn_startup_shortcut_sync(
        portal: Arc<dyn ShortcutService>,
        hotkeys: Arc<flick_application::HotkeyService>,
        settings: Option<Arc<flick_settings::SettingsService>>,
    ) {
        if std::env::var_os("FLICK_DISABLE_AUTO_BIND").is_some() {
            return;
        }
        tokio::spawn(async move {
            // system-first：系统已注册优先，其次库中显式配置，最后默认。
            let desired = match portal.toggle_search_trigger().await {
                Some(actual) => actual,
                None => match &settings {
                    Some(service) => crate::bootstrap::stored_toggle_shortcut(service)
                        .unwrap_or_else(|| {
                            flick_platform::shortcut::toggle_search_preferred_trigger().to_string()
                        }),
                    None => flick_platform::shortcut::toggle_search_preferred_trigger().to_string(),
                },
            };
            crate::bootstrap::apply_toggle_shortcut(
                portal.as_ref(),
                Some(hotkeys.as_ref()),
                settings.as_deref(),
                Some(desired),
            )
            .await;
        });
    }

    if !platform.session.is_wayland_session() {
        let diag = platform.session.probe_session();
        return Err(format!(
            "UnsupportedSession: requires Wayland. Session: {:?}. Use --headless.",
            diag.session_type
        ));
    }
    tracing::info!("Starting in graphical mode");

    let (host_event_tx, host_event_rx) = mpsc::unbounded_channel::<HostToUi>();
    let (ui_cmd_tx, ui_cmd_rx) = mpsc::unbounded_channel::<UiToHost>();
    let lifecycle = DaemonLifecycle::new();
    let background_lifecycle = lifecycle.clone();
    let background_error = Arc::new(Mutex::new(None));
    let background_error_for_thread = Arc::clone(&background_error);
    let background_panicked = Arc::new(AtomicBool::new(false));
    let background_panicked_for_thread = Arc::clone(&background_panicked);
    // 后台线程创建 SQLite 插件数据存储后通知主线程，供 shell 原生视图读取。
    let (plugin_data_tx, plugin_data_rx) = std::sync::mpsc::channel();
    let panic_lifecycle = background_lifecycle.clone();
    let panic_host_event_tx = host_event_tx.clone();
    let panic_error = Arc::clone(&background_error);
    let socket_path_for_cleanup = socket_path.clone();

    // 后台线程：所有由 Tokio 拥有的服务（IPC、Portal、协调器，
    // 以及工作线程）。UI 事件循环保留在进程主线程上。
    let bg_thread = std::thread::spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let rt = tokio::runtime::Runtime::new().expect("failed to create bg runtime");
            rt.block_on(async move {
                let lifecycle = background_lifecycle;
                // 数据目录是启动前提：解析失败时拒绝启动，不用 NoopPaths 降级，
                // 否则插件会静默拿不到数据目录，设置系统也无从初始化。
                let dirs = match flick_data::DataDirectories::discover() {
                    Ok(dirs) => dirs,
                    Err(error) => {
                        let message = format!("DataDirectories: {error}");
                        tracing::error!(%error, "failed to resolve data directory; refusing to start");
                        *background_error_for_thread
                            .lock()
                            .expect("background error mutex poisoned") = Some(message);
                        lifecycle.request_shutdown(ShutdownReason::StartupFailed);
                        let _ = host_event_tx.send(HostToUi::Shutdown);
                        return;
                    }
                };
                let paths: Arc<dyn PluginPaths> = Arc::new(dirs.clone());
                let host_info: Arc<flick_domain::HostInfo> =
                    Arc::new(platform.host_info.collect_host_info());
                let runtime = Arc::new(ActionRuntime::new(Arc::clone(&host_info), paths));
                // 显式使用系统链接打开器：默认门面故意不拉起浏览器，
                // 只有真正的宿主进程才把插件请求转给桌面。
                runtime.set_platform(Arc::new(PluginPlatformFacade::with_url_opener(
                    Arc::clone(&host_info),
                    Arc::clone(&platform.notifier),
                    Arc::new(flick_platform::SystemUrlOpener),
                )));
                // 内置插件注册失败只记录并跳过，不阻断宿主启动。
                flick_builtins::register_builtin(&runtime).await;
                // 拉起方要先建：进程表的 `with_spawner` 要它，按需拉起也用它。
                let plugin_runtime_dir = bootstrap::plugin_runtime_dir(&dirs);
                // 每次拉起一个新进程就换一个 epoch：插件自己看不出重启，得由
                // 宿主告诉它；宿主的回话路由也靠它认人。拉起方和进程表共用同
                // 一个计数器，后来按需拉起的进程才不会撞号。
                let epochs = Arc::new(crate::epochs::EpochCounter::new());
                let spawner = crate::plugin_windows::Spawner::new(
                    Arc::new(dirs.clone()),
                    plugin_runtime_dir.clone(),
                    Arc::clone(&epochs),
                );
                // 窗口总管先建出来：插件的 Surface 要到 CLI / 面板调用时才开，
                // 但进程此刻就到齐了。
                // 新拉起一个插件进程时 `HostBoot` 怎么拼：主题、设置快照、宿主
                // 信息、目录全都是**那一刻**才有的值，所以存的是拼装逻辑而不是
                // 拼好的结果。按需拉起的插件（第一次点它的动作）也走这里。
                let boot_dirs = dirs.clone();
                let boot_host_info = Arc::clone(&host_info);
                let plugin_windows = std::sync::Arc::new(
                    crate::plugin_windows::PluginWindows::new()
                        .with_spawner(spawner)
                        .with_boot_materials(move |plugin_id: &str| {
                            use flick_plugin::SettingsProvider;
                            // 每个值都取**此刻**的真值：设置、主题、窗口控制风格
                            // 都会在运行中被用户改掉，这份快照只描述拉起那一瞬间。
                            // 拿不到设置服务就用空快照——插件至少能跑，比拉不起来强。
                            let settings = bootstrap::build_settings_at(
                                Vec::new(),
                                boot_dirs.clone(),
                                flick_data::default_master_key_source(),
                            );
                            let (settings, theme, window_controls) = match settings {
                                Some(service) => (
                                    bootstrap::SettingsAdapter::new(Arc::clone(&service))
                                        .snapshot(plugin_id),
                                    crate::theme::snapshot(&boot_dirs, &service),
                                    crate::bootstrap::window_controls(&service),
                                ),
                                None => (
                                    flick_plugin::ConfigSnapshot::default(),
                                    flick_plugin::ThemeSnapshot::builtin(flick_plugin::ThemeMode::Dark),
                                    flick_plugin::WindowControlStyle::Auto,
                                ),
                            };
                            flick_plugin_protocol::HostBoot {
                                settings,
                                theme,
                                window_controls,
                                host_info: (*boot_host_info).clone(),
                                paths: bootstrap::plugin_paths_grant(&boot_dirs, plugin_id),
                            }
                        }),
                );
                // 进程表一建好就挂到运行时上：清单里声明过动作的进程外插件，
                // 到这里才在注册表里真正存在（之前只有一份清单，搜不到也点不动）。
                // 动作第一次被调用时才拉起那台进程，不必等这里。
                //
                // 必须赶在扫描插件之前：注册那一刻的动作展开就要它，
                // 只声明在清单里的进程外插件，靠它把自己变成一条条可调用的动作。
                // 挂晚了的话，这类插件会因为没有动作而整个注册失败——那时已经
                // 太迟，`attach_remote_actions` 也没有可补的对象。
                plugin_windows.attach_to_runtime(&runtime).await;
                // 外部插件（cargo xtask plugins sync 生成的桥接 crate）。
                let mut external = flick_plugin_register::register_all(&runtime).await;
                // 进程外插件：用户放进配置目录的那些，靠扫描发现。顺序放在桥接
                // crate 之后——同一份清单两处都声明时，以编译进来的那份为准。
                let scanned = sub_process::register_sub_process_plugins(&runtime, &dirs).await;
                if !scanned.is_empty() {
                    tracing::info!(count = scanned.len(), "registered sub-process plugins");
                }
                external.extend(scanned);
                if !external.is_empty() {
                    tracing::info!(count = external.len(), "registered external plugins");
                }
                // 进程外插件：按清单的 startup 决定是否立刻拉起。启动失败只记录，
                // 动作照旧留在运行时里——真去调用时还能再试一次。
                let mut supervisors: Vec<flick_plugin_ipc::PluginSupervisor> = Vec::new();
                for plugin_id in sub_process::eager_plugins(&external) {
                    match crate::epochs::spawn_sub_process(
                        &dirs,
                        &plugin_runtime_dir,
                        &plugin_id,
                        epochs.next(),
                        flick_plugin_ipc::SpawnReason::Startup,
                    )
                    .await
                    {
                        Ok(supervisor) => supervisors.push(supervisor),
                        Err(error) => tracing::warn!(%plugin_id, %error, "插件进程启动失败"),
                    }
                }
                if !supervisors.is_empty() {
                    tracing::info!(count = supervisors.len(), "started plugin processes");
                }
                // 进程表在上面扫插件之前就建好并挂上了（见那里的注释）。
                // 插件回帧（尺寸请求、底栏、导航）由一条收帧任务投给订阅方，
                // 这里登记谁接：改派表自己。
                let (plugin_frame_tx, mut plugin_frame_rx) =
                    mpsc::unbounded_channel::<flick_plugin_ipc::PluginMessage>();
                plugin_windows.subscribe(plugin_frame_tx).await;
                for supervisor in supervisors {
                    plugin_windows.add(supervisor).await;
                }
                // 原生 Surface 元数据只用于插件目录；在后台线程同步到运行时，
                // UI 线程的注册表继续负责创建视图。
                let mut metadata_registry = flick_plugin_ui::NativeSurfaceRegistry::new();
                flick_builtins_gui::register_native(&mut metadata_registry);
                flick_plugin_register::register_native(&mut metadata_registry);
                let mut metadata = metadata_registry.metas();
                // 进程外插件的 Surface 只存在于各自的进程里，宿主没有代码可问：
                // 它们的清单来自握手时的 `Hello`，得一并交给运行时，否则
                // `--surface <plugin_id> <surface_id>` 会解析不到任何条目。
                metadata.extend(plugin_windows.declared_surfaces().await);
                runtime.set_native_surface_metadata(metadata);
                // 插件激活推迟到设置与插件数据存储注入之后：`activate` 拿到的
                // 上下文必须已含该插件的设置快照与数据存储。
                let runtime_port = Arc::new(bootstrap::RuntimeAdapter {
                    runtime: runtime.clone(),
                }) as Arc<dyn RuntimePort>;

                // 全局快捷键：绑定存于 <data>/hotkeys.json，触发统一走 InvocationService。
                let hotkey_store = Arc::new(flick_data::HotkeyStore::new(&dirs));
                let hotkey_bindings = hotkey_store.load().unwrap_or_else(|error| {
                    tracing::warn!(%error, "failed to load hotkey bindings; starting with an empty list");
                    Vec::new()
                });
                let hotkeys = Arc::new(flick_application::HotkeyService::new(
                    flick_application::invocation::InvocationService::new(Arc::clone(&runtime_port)),
                    hotkey_bindings,
                ));

                // 主页服务需要数据目录统计插件体积；`init_settings` 会消费 `dirs`，
                // 所以先克隆一份留给 HomeService。
                let home_dirs = dirs.clone();

                // 设置系统先于 UI 工作线程与协调器初始化：UI 线程要处理 `SetTheme`，
                // 还要把设置变更热转发给 shell（主题、结果条数上限）；协调器则需要
                // 持久化的使用统计（frecency 与「最近使用」）。
                let settings = bootstrap::init_settings(&runtime, Some(dirs.clone())).await;

                // 插件私有数据与设置共用同一个 SQLite；没有设置存储时插件数据 API 返回不可用。
                // 进程外插件此刻都起来了，但激活必须排在设置与数据存储注入之后
                // （它们的 `activate` 一开始就要读自己的设置），所以放在这里：
                // 密码保存的 `plugin_windows` 与 `settings` 都到手了。
                if let Some(service) = settings.as_ref() {
                    use flick_plugin::SettingsProvider;
                    let adapter = bootstrap::SettingsAdapter::new(std::sync::Arc::clone(service));
                    let chrome = crate::plugin_windows::HostChrome {
                        theme: crate::theme::snapshot(&dirs, service),
                        window_controls: crate::bootstrap::window_controls(service),
                    };
                    for plugin_id in plugin_windows.supervisors().await {
                        let boot = flick_plugin_protocol::HostBoot {
                            settings: adapter.snapshot(&plugin_id),
                            theme: chrome.theme.clone(),
                            window_controls: chrome.window_controls,
                            host_info: (*host_info).clone(),
                            paths: bootstrap::plugin_paths_grant(&dirs, &plugin_id),
                        };
                        plugin_windows.activate(&plugin_id, boot).await;
                    }
                }
                let plugin_data_store = settings.as_ref().map(|service| {
                    std::sync::Arc::new(flick_data::SqlitePluginDataStore::new(
                        std::sync::Arc::clone(service.storage()),
                    )) as std::sync::Arc<dyn flick_domain::plugin_data::PluginDataStore>
                });
                if let Some(store) = plugin_data_store.as_ref() {
                    runtime.set_plugin_data_store(store.clone());
                }
                let _ = plugin_data_tx.send(plugin_data_store);

                // 使用统计：设置存储可用时落 SQLite，否则退回内存版（重启即丢）。
                let usage: Arc<dyn flick_domain::UsageStore> = match &settings {
                    Some(service) => Arc::new(flick_data::SqliteUsageStore::new(Arc::clone(
                        service.storage(),
                    ))),
                    None => {
                        tracing::warn!(
                            "usage stats will not be persisted: settings storage unavailable"
                        );
                        Arc::new(flick_application::InMemoryUsageStore::new())
                    }
                };

                // 主页服务：ui_worker 处理主页快照/动作/设置写入的唯一入口。
                // `use flick_domain::*` 也导入了 `home` 模块，这里用 `crate::` 显式指向本 crate 的服务。
                let home_service = Arc::new(crate::home::HomeService::new(
                    Arc::clone(&runtime),
                    flick_application::invocation::InvocationService::new(Arc::clone(&runtime_port)),
                    settings.clone(),
                    home_dirs.clone(),
                    Arc::clone(&hotkey_store),
                    Arc::clone(&usage),
                ));

                // 观察型 sink：每次面板唤出 / 调用完成都刷新「最近使用」一行；
                // 最外层把动作结果里的 `Notice` 转成桌面通知。
                // 进程外插件的窗口得由插件自己开，而外壳收到 `SurfaceOpened`
                // 就会去渲染——它没有那段视图代码，只能画「页面不可用」。所以
                // 在事件放过去之前先请插件开窗。
                let chrome =
                    bootstrap::host_chrome(Some(&dirs), settings.as_deref());
                let sink: Arc<dyn flick_application::HostEventSink> =
                    Arc::new(bootstrap::NotifyingSink::new(
                        Arc::new(bootstrap::RecentRefreshingSink::new(
                            Arc::new(bootstrap::PluginWindowOpeningSink::new(
                                Arc::new(bootstrap::ChannelEventSink {
                                    tx: host_event_tx.clone(),
                                }),
                                std::sync::Arc::clone(&plugin_windows),
                                chrome,
                            )),
                            Arc::clone(&home_service),
                            host_event_tx.clone(),
                        )),
                        Arc::clone(&platform.notifier),
                    ));

                let coordinator = Arc::new(ApplicationCoordinator::new_with_usage(
                    Arc::clone(&runtime_port),
                    sink,
                    Arc::clone(&usage),
                ));

                // 快捷键重绑信号：forwarder 只发通知，绑定由 portal 就绪后的 worker 执行。
                // `Notify` 用 `notify_one`（会留 permit），worker 晚一步开始等待也不会丢信号。
                let rebind_notify = Arc::new(tokio::sync::Notify::new());

                if let Some(service) = &settings {
                    bootstrap::wire_settings(&runtime, service);
                    bootstrap::spawn_retention_worker(Arc::clone(service), lifecycle.token());
                    bootstrap::spawn_settings_forwarder(
                        Arc::clone(service),
                        home_dirs.clone(),
                        Arc::clone(&runtime),
                        host_event_tx.clone(),
                        lifecycle.token(),
                        Arc::clone(&rebind_notify),
                        Some(std::sync::Arc::clone(&plugin_windows)),
                    );
                }

                // 设置与插件数据存储都已就位，此刻激活才能让 `activate` 的上下文完整。
                runtime.activate_all_plugins().await;

                // Portal 前延迟注入槽：ui_worker 需要在捕获快捷键时访问 portal，
                // 而 portal 依赖稍后才创建的 intent_tx，故先建槽、构造后回填。
                let portal_slot: Arc<tokio::sync::Mutex<Option<Arc<dyn ShortcutService>>>> =
                    Arc::new(tokio::sync::Mutex::new(None));
                let ui_portal_slot = Arc::clone(&portal_slot);
                let ui_hotkeys = Arc::clone(&hotkeys);

                let ui_worker_lifecycle = lifecycle.clone();
                let ui_coordinator = coordinator.clone();
                let ui_settings = settings.clone();
                let ui_home = Arc::clone(&home_service);
                let ui_host_tx = host_event_tx.clone();
                let ui_notifier = Arc::clone(&platform.notifier);
                let ui_plugin_windows = std::sync::Arc::clone(&plugin_windows);
                let ui_worker = tokio::spawn(async move {
                    let mut rx = ui_cmd_rx;
                    loop {
                        tokio::select! {
                            _ = ui_worker_lifecycle.cancelled() => break,
                            command = rx.recv() => match command {
                                // 主题切换需要落库：写设置系统后由变更转发广播给所有窗口。
                                Some(UiToHost::SetTheme { mode }) => {
                                    if let Some(service) = &ui_settings {
                                        let key = SettingKey::new(
                                            SettingNamespace::Core,
                                            "theme.mode",
                                        );
                                        let value = SettingValue::Enum(
                                            mode.as_str().to_string(),
                                        );
                                        if let Err(error) = service.set(&key, value) {
                                            tracing::warn!(%error, "failed to persist theme setting");
                                        }
                                    }
                                }
                                // 主页快照聚合可能扫目录，放后台任务，不阻塞 ui_worker。
                                Some(UiToHost::HomeRequest { request_id }) => {
                                    let service = Arc::clone(&ui_home);
                                    let tx = ui_host_tx.clone();
                                    tokio::spawn(async move {
                                        let event = match service.snapshot().await {
                                            Ok(snapshot) => HostToUi::HomeSnapshot { request_id, snapshot },
                                            Err(message) => HostToUi::HomeSnapshotFailed { request_id, message },
                                        };
                                        let _ = tx.send(event);
                                    });
                                }
                                // 主页/最近使用发起的统一 `Invoke`（无代次）：交给
                                // `HomeService`，与搜索面板走同一 `Entry` 模型。
                                Some(UiToHost::Invoke { generation: None, invocation_id, entry, .. }) => {
                                    let service = Arc::clone(&ui_home);
                                    let tx = ui_host_tx.clone();
                                    let notifier = Arc::clone(&ui_notifier);
                                    tokio::spawn(async move {
                                        let event = service.invoke_entry(invocation_id, entry).await;
                                        // 主页条目也可能返回 `Notice`：交给统一出口发系统通知。
                                        crate::bootstrap::send_host_event(&tx, event, &notifier);
                                    });
                                }
                                // 搜索面板的 `Invoke`（带代次）由协调器处理，落到默认分支。
                                // 设置写入统一走 `HomeService`：它与主页快照共用
                                // 「未初始化设置系统」的错误文案，避免两套实现漂移。
                                // 这里用 `spawn_blocking` 而不是 `spawn`：`SettingsService::set`
                                // 会同步拿 SQLite 的 `Mutex<Connection>` 并开 Immediate 事务，
                                // 放在 ui_worker 上会卡住其余 UI 命令。
                                Some(UiToHost::SetSetting { key, value }) => {
                                    let service = Arc::clone(&ui_home);
                                    let tx = ui_host_tx.clone();
                                    tokio::task::spawn_blocking(move || {
                                        if let Err(error) = service.set_setting(&key, value) {
                                            tracing::warn!(%error, "failed to persist setting from home page");
                                            // 写失败也要让外壳重拉，否则界面会停留在用户以为成功的状态。
                                            let _ = tx.send(HostToUi::SettingsChanged {
                                                namespace: key.namespace.as_str().to_string(),
                                            });
                                        }
                                    });
                                }
                                Some(UiToHost::ResetSetting { key }) => {
                                    let service = Arc::clone(&ui_home);
                                    let tx = ui_host_tx.clone();
                                    tokio::task::spawn_blocking(move || {
                                        if let Err(error) = service.reset_setting(&key) {
                                            tracing::warn!(%error, "failed to reset setting from home page");
                                            let _ = tx.send(HostToUi::SettingsChanged {
                                                namespace: key.namespace.as_str().to_string(),
                                            });
                                        }
                                    });
                                }
                                // 主题文件导入：读取校验、复制到用户主题目录并刷新
                                // `theme.name` 的可选值；完成后通知外壳重拉主页快照。
                                Some(UiToHost::ImportTheme { path }) => {
                                    let service = Arc::clone(&ui_home);
                                    let tx = ui_host_tx.clone();
                                    tokio::spawn(async move {
                                        let event = match service.import_theme(path).await {
                                            Ok(theme) => HostToUi::ThemeImportResult {
                                                ok: true,
                                                message: format!("imported {}", theme.id),
                                                theme_id: Some(theme.id),
                                            },
                                            Err(message) => HostToUi::ThemeImportResult {
                                                ok: false,
                                                message,
                                                theme_id: None,
                                            },
                                        };
                                        let _ = tx.send(event);
                                        let _ = tx.send(HostToUi::SettingsChanged {
                                            namespace: "core".to_string(),
                                        });
                                    });
                                }
                                // 捕获快捷键：暂停时释放 Portal 会话（解绑全部全局键），
                                // 恢复时按库值/默认重新绑定。
                                Some(UiToHost::SuspendShortcuts { suspended }) => {
                                    let slot = Arc::clone(&ui_portal_slot);
                                    let hotkeys = Arc::clone(&ui_hotkeys);
                                    let settings = ui_settings.clone();
                                    tokio::spawn(async move {
                                        let portal = slot.lock().await.clone();
                                        let Some(portal) = portal else {
                                            tracing::warn!(
                                                "SuspendShortcuts ignored: portal not ready"
                                            );
                                            return;
                                        };
                                        if suspended {
                                            if let Err(error) = portal.release_session().await {
                                                tracing::warn!(
                                                    ?error,
                                                    "failed to release portal session for shortcut capture"
                                                );
                                            }
                                            return;
                                        }
                                        let desired = match &settings {
                                            Some(service) => {
                                                crate::bootstrap::stored_toggle_shortcut(service)
                                                    .unwrap_or_else(|| {
                                                        flick_platform::shortcut::
                                                            toggle_search_preferred_trigger()
                                                            .to_string()
                                                    })
                                            }
                                            None => flick_platform::shortcut::
                                                toggle_search_preferred_trigger()
                                                .to_string(),
                                        };
                                        crate::bootstrap::apply_toggle_shortcut(
                                            portal.as_ref(),
                                            Some(hotkeys.as_ref()),
                                            settings.as_deref(),
                                            Some(desired),
                                        )
                                        .await;
                                    });
                                }
                                // 外壳发现 Surface 没注册：这里才决定要弹系统通知。
                                Some(UiToHost::SurfaceNotFound {
                                    plugin_id,
                                    surface_id,
                                }) => {
                                    crate::bootstrap::notify_message(
                                        &crate::bootstrap::surface_not_found_message(
                                            plugin_id.as_deref(),
                                            &surface_id,
                                        ),
                                        &ui_notifier,
                                    );
                                }
                                // 插件在 Surface 运行期请求的通知：统一走系统通知。
                                Some(UiToHost::Surface(SurfaceEvent::Notice { message })) => {
                                    crate::bootstrap::notify_message(&message, &ui_notifier);
                                }
                                // 会话结束：协调器清运行时记录，窗口这边也得跟着关，
                                // 否则插件进程里的窗口会比宿主的面板活得久。
                                Some(UiToHost::Surface(event @ SurfaceEvent::Closed { .. })) => {
                                    let session_id = match &event {
                                        SurfaceEvent::Closed { session_id } => *session_id,
                                        _ => unreachable!("分支已限定为 Closed"),
                                    };
                                    ui_coordinator
                                        .handle_ui(UiToHost::Surface(event))
                                        .await;
                                    ui_plugin_windows.close(session_id).await;
                                }
                                Some(command) => ui_coordinator.handle_ui(command).await,
                                None => break,
                            }
                        }
                    }
                });

                let (intent_tx, mut intent_rx) = mpsc::unbounded_channel::<UiIntent>();

                // 系统托盘：与全局快捷键共用 `intent_tx` 唤起面板。
                if flick_platform::tray::tray_enabled() {
                    let (tray_tx, mut tray_rx) = mpsc::unbounded_channel();
                    match platform.tray.spawn(tray_tx) {
                        Ok(()) => {
                            let tray_lifecycle = lifecycle.clone();
                            let tray_intents = intent_tx.clone();
                            tokio::spawn(async move {
                                loop {
                                    tokio::select! {
                                        _ = tray_lifecycle.cancelled() => break,
                                        event = tray_rx.recv() => match event {
                                            Some(event) => match tray_action(event) {
                                                TrayAction::ShowPanel => {
                                                    let _ = tray_intents.send(UiIntent::ShowSearchPanel {
                                                        activation_token: None,
                                                    });
                                                }
                                                TrayAction::ShowHome(tab) => {
                                                    let _ = tray_intents.send(UiIntent::ShowHome { tab });
                                                }
                                                TrayAction::Shutdown => {
                                                    tray_lifecycle
                                                        .request_shutdown(ShutdownReason::TrayQuit);
                                                    break;
                                                }
                                            },
                                            None => break,
                                        }
                                    }
                                }
                            });
                        }
                        Err(error) => tracing::warn!(%error, "system tray not started"),
                    }
                }
                intents.set(Arc::new(bootstrap::ChannelIntentSink {
                    tx: intent_tx.clone(),
                    hotkeys: Some(Arc::clone(&hotkeys)),
                }));
                let portal = platform.shortcuts.clone();
                *portal_slot.lock().await = Some(Arc::clone(&portal));
                match portal.initialize().await {
                    Ok(snapshot) => {
                        tracing::info!(?snapshot, "Portal initialized");
                        // 启动即申请全局快捷键：GNOME 的 GlobalShortcuts 走
                        // BindShortcuts，会弹一次系统授权对话框。放到后台任务里
                        // 执行，避免阻塞 IPC/UI 启动。设置 FLICK_DISABLE_AUTO_BIND=1
                        // 可关闭自动绑定（改用 `flick shortcuts configure`）。
                        spawn_startup_shortcut_sync(
                            Arc::clone(&portal),
                            Arc::clone(&hotkeys),
                            settings.clone(),
                        );
                // 设置里的唤出快捷键变化后重绑；与启动绑定共用同一套 specs 构造。
                // 两个初始化分支（首次成功 / 重试成功）互斥，只会起一条 worker。
                let worker_portal = Arc::clone(&portal);
                let worker_hotkeys = Arc::clone(&hotkeys);
                let worker_settings = settings.clone();
                let worker_rebind = Arc::clone(&rebind_notify);
                let worker_lifecycle = lifecycle.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = worker_lifecycle.cancelled() => break,
                            _ = worker_rebind.notified() => {}
                        }
                        let desired = match &worker_settings {
                            Some(service) => crate::bootstrap::stored_toggle_shortcut(service)
                                .unwrap_or_else(|| {
                                    flick_platform::shortcut::toggle_search_preferred_trigger()
                                        .to_string()
                                }),
                            None => flick_platform::shortcut::toggle_search_preferred_trigger()
                                .to_string(),
                        };
                        crate::bootstrap::apply_toggle_shortcut(
                            worker_portal.as_ref(),
                            Some(worker_hotkeys.as_ref()),
                            worker_settings.as_deref(),
                            Some(desired),
                        )
                        .await;
                    }
                });

                    }
                    Err(error) => {
                        let snapshot = portal.diagnostics().await;
                        tracing::warn!(
                            ?error,
                            ?snapshot,
                            "Portal init failed; IPC remains available"
                        );
                        // 启动竞态自愈：登录时 xdg-desktop-portal / GNOME 后端可能
                        // 尚未就绪，首轮 CreateSession 会以 unavailable 失败。
                        // 后台有限次重试，成功后自动绑定（FLICK_DISABLE_PORTAL_RETRY=1 可关闭）。
                        if std::env::var_os("FLICK_DISABLE_PORTAL_RETRY").is_none() {
                            let retry_portal = Arc::clone(&portal);
                            let retry_hotkeys = Arc::clone(&hotkeys);
                            let retry_settings = settings.clone();
                            let retry_settings_for_rebind = settings.clone();
                            let retry_rebind = Arc::clone(&rebind_notify);
                            let retry_portal_for_rebind = Arc::clone(&portal);
                            let retry_hotkeys_for_rebind = Arc::clone(&hotkeys);
                            tokio::spawn(async move {
                                for attempt in 1..=10u32 {
                                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                                    match retry_portal.reconnect().await {
                                        Ok(snapshot) => {
                                            tracing::info!(
                                                ?snapshot,
                                                attempt,
                                                "Portal reconnected after startup race"
                                            );
                                            spawn_startup_shortcut_sync(
                                                retry_portal,
                                                retry_hotkeys,
                                                retry_settings,
                                            );
                                            // 同上：设置变更后重绑（重试分支里没有 lifecycle 句柄，
                                            // 用 portal 生命周期兜底即可）。
                                            let worker_portal = Arc::clone(&retry_portal_for_rebind);
                                            let worker_hotkeys = Arc::clone(&retry_hotkeys_for_rebind);
                                            let worker_settings = retry_settings_for_rebind.clone();
                                            let worker_rebind = Arc::clone(&retry_rebind);
                                            tokio::spawn(async move {
                                                loop {
                                                    worker_rebind.notified().await;
                                                    let desired = match &worker_settings {
                                                        Some(service) => {
                                                            crate::bootstrap::stored_toggle_shortcut(service)
                                                                .unwrap_or_else(|| {
                                                                    flick_platform::shortcut::toggle_search_preferred_trigger()
                                                                        .to_string()
                                                                })
                                                        }
                                                        None => flick_platform::shortcut::
                                                            toggle_search_preferred_trigger()
                                                            .to_string(),
                                                    };
                                                    crate::bootstrap::apply_toggle_shortcut(
                                                        worker_portal.as_ref(),
                                                        Some(worker_hotkeys.as_ref()),
                                                        worker_settings.as_deref(),
                                                        Some(desired),
                                                    )
                                                    .await;
                                                }
                                            });

                                            return;
                                        }
                                        Err(retry_error) => tracing::debug!(
                                            ?retry_error,
                                            attempt,
                                            "Portal startup retry failed"
                                        ),
                                    }
                                }
                                tracing::warn!(
                                    "Portal startup retries exhausted; run `flick shortcuts reconnect` to retry"
                                );
                            });
                        }
                    }
                }

                let intent_worker_lifecycle = lifecycle.clone();
                let intent_coordinator = coordinator.clone();
                let intent_worker = tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = intent_worker_lifecycle.cancelled() => break,
                            intent = intent_rx.recv() => match intent {
                                Some(intent) => intent_coordinator.handle_intent(intent),
                                None => break,
                            }
                        }
                    }
                });

                // 关闭时停掉插件生命周期（含设置订阅任务），先留一份句柄。
                let runtime_shutdown = Arc::clone(&runtime);
                // 插件窗口开窗时要现读主题包，目录得跟改派表一起活着。
                let dirs_for_dispatcher = dirs.clone();
                let dispatcher = bootstrap::create_ipc_dispatcher(
                    runtime,
                    settings,
                    Some(std::sync::Arc::clone(&plugin_windows)),
                    coordinator,
                    host_event_tx.clone(),
                    intent_tx,
                    Some(Arc::clone(&portal)),
                    Some(Arc::clone(&hotkeys)),
                    Some(Arc::clone(&hotkey_store)),
                    Arc::clone(&platform.notifier),
                    Arc::clone(&platform.session),
                    socket_path.clone(),
                    lifecycle.clone(),
                    Some(dirs_for_dispatcher),
                );
                // 插件回帧泵：把插件进程发来的消息翻成外壳事件（目前是尺寸请求）。
                let frame_dispatcher = std::sync::Arc::clone(&dispatcher);
                let frame_lifecycle = lifecycle.clone();
                let plugin_frame_pump = tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = frame_lifecycle.cancelled() => break,
                            message = plugin_frame_rx.recv() => match message {
                                Some(message) => frame_dispatcher.on_plugin_message(&message),
                                None => break,
                            }
                        }
                    }
                });

                let handle =
                    match bootstrap::bind_and_run_ipc(&socket_path, dispatcher, lifecycle.token())
                        .await
                    {
                        Ok(handle) => Some(handle),
                        Err(error) => {
                            let message = format!("IPC: {error}");
                            tracing::error!("{message}");
                            *background_error_for_thread
                                .lock()
                                .expect("background error mutex poisoned") = Some(message);
                            lifecycle.request_shutdown(ShutdownReason::StartupFailed);
                            None
                        }
                    };

                let mut sigterm = match signal(SignalKind::terminate()) {
                    Ok(signal) => Some(signal),
                    Err(error) => {
                        tracing::warn!(%error, "SIGTERM handling is unavailable");
                        None
                    }
                };

                if let Some(sigterm) = sigterm.as_mut() {
                    tokio::select! {
                        result = tokio::signal::ctrl_c() => {
                            if let Err(error) = result {
                                tracing::warn!(%error, "Ctrl+C handling failed");
                            }
                            lifecycle.request_shutdown(ShutdownReason::Signal);
                        }
                        _ = sigterm.recv() => lifecycle.request_shutdown(ShutdownReason::Signal),
                        _ = lifecycle.cancelled() => {}
                    }
                } else {
                    tokio::select! {
                        result = tokio::signal::ctrl_c() => {
                            if let Err(error) = result {
                                tracing::warn!(%error, "Ctrl+C handling failed");
                            }
                            lifecycle.request_shutdown(ShutdownReason::Signal);
                        }
                        _ = lifecycle.cancelled() => {}
                    }
                }

                // 先让插件收尾（落盘、停索引），再收进程：`deactivate` 要给
                // 插件时间处理完，而 `Shutdown` 之后它就没有执行上下文了。
                for plugin_id in plugin_windows.supervisors().await {
                    plugin_windows.deactivate(&plugin_id).await;
                }
                // 收进程本身也要给点时间：`deactivate` 是异步的，紧跟着的
                // `Shutdown` 会排在它后面同一根连接上，所以这里不必额外等。
                // 先收插件进程：它们的窗口还挂在界面上，宿主窗口先关的话，
                // 插件那边会看到「宿主没了」而走异常路径。
                plugin_windows.shutdown_all().await;
                plugin_frame_pump.abort();
                let _ = host_event_tx.send(HostToUi::Shutdown);
                portal.shutdown().await;
                if let Some(handle) = handle {
                    bootstrap::shutdown(handle).await;
                }
                runtime_shutdown.deactivate_all_plugins().await;
                let _ = ui_worker.await;
                let _ = intent_worker.await;
            });
        }));

        if result.is_err() {
            let message = "background runtime panicked".to_string();
            tracing::error!("{message}");
            *panic_error.lock().expect("background error mutex poisoned") = Some(message);
            background_panicked_for_thread.store(true, Ordering::Release);
            panic_lifecycle.request_shutdown(ShutdownReason::StartupFailed);
            let _ = panic_host_event_tx.send(HostToUi::Shutdown);
        }
    });

    tracing::info!("Launching GPUI on main thread");
    // 等待后台线程把插件数据存储交出；超时则退化为无持久化（独立 demo 行为）。
    let plugin_data = plugin_data_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .ok()
        .flatten();
    let shell_config = bootstrap::load_shell_config();
    let mut native_registry = flick_plugin_ui::NativeSurfaceRegistry::new();
    flick_builtins_gui::register_native(&mut native_registry);
    // 外部插件的原生 Surface 工厂（由 `cargo xtask plugins sync` 生成）。
    flick_plugin_register::register_native(&mut native_registry);
    flick_shell_gpui::run_with_config(
        ui_cmd_tx,
        host_event_rx,
        shell_config,
        std::sync::Arc::new(native_registry),
        plugin_data,
        Arc::clone(&screen),
    );
    lifecycle.request_shutdown(ShutdownReason::ShellExited);
    let background_thread_panicked = bg_thread.join().is_err();
    if background_thread_panicked || background_panicked.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&socket_path_for_cleanup);
    }

    match background_error
        .lock()
        .expect("background error mutex poisoned")
        .take()
    {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tray_tests {
    use super::{TrayAction, tray_action};
    use flick_domain::HomeTab;
    use flick_platform::tray::TrayEvent;

    #[test]
    fn activate_shows_panel() {
        assert_eq!(tray_action(TrayEvent::Activate), TrayAction::ShowPanel);
    }

    #[test]
    fn quit_requests_shutdown() {
        assert_eq!(tray_action(TrayEvent::Quit), TrayAction::Shutdown);
    }

    #[test]
    fn home_menu_opens_overview_page() {
        assert_eq!(
            tray_action(TrayEvent::Home),
            TrayAction::ShowHome(HomeTab::Overview)
        );
    }

    #[test]
    fn settings_menu_opens_preferences_page() {
        assert_eq!(
            tray_action(TrayEvent::Settings),
            TrayAction::ShowHome(HomeTab::Preferences)
        );
    }

    #[test]
    fn about_menu_opens_about_page() {
        assert_eq!(
            tray_action(TrayEvent::About),
            TrayAction::ShowHome(HomeTab::About)
        );
    }
}
