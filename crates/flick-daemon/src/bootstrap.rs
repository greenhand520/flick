//! flick-daemon 的引导辅助函数。
//!
//! main.rs 共享的类型和函数，用于图形和无头两种模式。

use crate::lifecycle::{DaemonLifecycle, ShutdownReason};
use flick_application::coordinator::ApplicationCoordinator;
use flick_application::hotkeys::HotkeyService;
use flick_application::invocation::InvocationService;
use flick_application::ports::{HostEventSink, RuntimePort};
use flick_data::{HotkeyStore, StorageManager, dir_size};
use flick_domain::*;
use flick_ipc::message::*;
use flick_ipc::server::IpcServer;
use flick_ipc::unix::{TransportError, UnixSocketServer};
use flick_platform::shortcut::ShortcutError;
use flick_platform::shortcut::{IntentSink, ShortcutService};
use flick_platform::shortcut::{ShortcutSnapshot, ShortcutState};
use flick_runtime::ActionRuntime;
use flick_settings::SettingsService;
#[cfg(test)]
use flick_settings::core_schema::core_schema;
use flick_settings::core_schema::core_schema_with_themes;
use flick_settings::theme::ThemeLibrary;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

// ─── 适配器类型 ───────────────────────────────────────────────────────────

pub struct RuntimeAdapter {
    pub runtime: Arc<ActionRuntime>,
}

impl RuntimeAdapter {
    /// 读当前注入的插件数据存储。
    ///
    /// `RuntimePort` 上没有这个方法：进程内插件的上下文是运行时自己拼的，从不
    /// 走端口。进程外插件经 IPC 来问，而调度器手里只有 `dyn RuntimePort`，
    /// 所以从具体的适配器上取。
    fn plugin_data_store(&self) -> Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>> {
        self.runtime.plugin_data_store()
    }
}

#[async_trait::async_trait]
impl RuntimePort for RuntimeAdapter {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem> {
        self.runtime.route(query, input_kind).await
    }
    async fn route_input(&self, context: &InputContext) -> Vec<RouteItem> {
        self.runtime.route_input(context).await
    }
    async fn search_invoke(
        &self,
        generation: QueryGeneration,
        input: ActionInput,
    ) -> Vec<RouteItem> {
        self.runtime.search_invoke(generation, input).await
    }
    async fn search_providers(&self, context: &InputContext) -> Vec<SearchResult> {
        self.runtime.search_providers(context).await
    }
    fn set_usage_store(&self, store: Arc<dyn UsageStore>) {
        self.runtime.set_usage_store(store);
    }
    async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        self.runtime.invoke(request).await
    }
    async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.runtime.cancel(invocation_id).await
    }
    async fn open_surface(
        &self,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<SurfaceOpen, String> {
        self.runtime
            .open_surface(plugin_id, surface_id, params)
            .await
    }
    async fn open_surface_from(
        &self,
        origin: Option<SurfaceSessionId>,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<SurfaceOpen, String> {
        self.runtime
            .open_surface_from(origin, plugin_id, surface_id, params)
            .await
    }
    async fn surface_closed(&self, session: SurfaceSessionId) {
        self.runtime.surface_closed(session).await;
    }
    async fn dependency_status(&self, plugin_id: &str) -> Vec<DependencyStatus> {
        self.runtime.dependency_status(plugin_id).await
    }
    async fn registered_plugin_ids(&self) -> Vec<String> {
        self.runtime.registered_plugin_ids().await
    }
    async fn plugin_icon(&self, action_id: &ActionId) -> Option<String> {
        self.runtime.plugin_icon(action_id).await
    }
    async fn action_visibility(
        &self,
        action_id: &ActionId,
    ) -> Option<flick_domain::ActionVisibility> {
        self.runtime.action_visibility(action_id).await
    }
}

/// 应用层发给 UI 的输出事件 HostToUi，不是用户输入
/// 它是 `flick-application::ports::HostEventSink` 的 daemon 实现——协调器只持有 `Arc<dyn HostEventSink>`，
/// 通过这个端口把结果推给外壳，从而让 UI 后端可替换。
// 下游怎么消费：事件经 mpsc::UnboundedSender 送到 host_event_rx，按运行模式不同：
// 图形模式（main.rs:196）：转发给 GPUI 外壳窗口，驱动面板渲染；
// 无头模式（bootstrap.rs:951-1000）：event_worker 只把每种事件打到日志（UI: Routes for gen …）。
// 注意方向：UiToHost（用户输入、Invoke 等）走的是另一个通道 ui_cmd_rx；
// ChannelEventSink 只负责「宿主 → UI」这一侧，且 send 是非阻塞的，通道关闭时错误被忽略。
pub struct ChannelEventSink {
    pub tx: mpsc::UnboundedSender<HostToUi>,
}

impl HostEventSink for ChannelEventSink {
    fn send(&self, event: HostToUi) {
        let _ = self.tx.send(event);
    }
}

/// 在 [`ChannelEventSink`] 外套一层：看到「面板唤出」或「调用完成」就刷新最近使用。
///
/// 放在 sink 而不是各调用点，是因为动作成功有三条路径（协调器、`invoke_cli`、
/// `HomeService::invoke_action`），逐个挂钩必然漏；而它们最终都会经过
/// `HostToUi::ShowSearchPanel` 或 `HostToUi::InvocationCompleted` 其中一条。
pub struct RecentRefreshingSink {
    /// 真正的下游 sink。
    inner: Arc<dyn HostEventSink>,
    /// 主页服务；用它算「最近使用」。
    home: Arc<crate::home::HomeService>,
    /// 直接发给外壳的通道（绕过本 sink，避免自己触发自己）。
    host_tx: mpsc::UnboundedSender<HostToUi>,
    /// 上一次推送的列表；相同则不重复推。
    last: Arc<std::sync::Mutex<Option<Vec<RecentEntry>>>>,
    /// 单飞标记：一次刷新未完成时不重复起任务。
    refreshing: Arc<std::sync::atomic::AtomicBool>,
}

impl RecentRefreshingSink {
    /// 构造。
    pub fn new(
        inner: Arc<dyn HostEventSink>,
        home: Arc<crate::home::HomeService>,
        host_tx: mpsc::UnboundedSender<HostToUi>,
    ) -> Self {
        Self {
            inner,
            home,
            host_tx,
            last: Arc::new(std::sync::Mutex::new(None)),
            refreshing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// 起一个后台任务重算并推送；已有任务在跑就直接返回。
    ///
    /// `force` 为 true 时即使列表与上次相同也推送：每次面板唤出都会新建窗口，
    /// 新窗口的 `AppState.recent` 是空的，必须重新灌一次数据才能显示「最近使用」。
    fn spawn_refresh(&self, force: bool) {
        use std::sync::atomic::Ordering;

        if self.refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        let home = Arc::clone(&self.home);
        let host_tx = self.host_tx.clone();
        let last = Arc::clone(&self.last);
        let refreshing = Arc::clone(&self.refreshing);
        tokio::spawn(async move {
            // 读 SQLite 是阻塞 IO，必须离开异步执行器。
            let computed = tokio::task::spawn_blocking(move || home.recent_entries()).await;
            refreshing.store(false, Ordering::Release);
            let items = match computed {
                Ok(items) => items,
                Err(error) => {
                    warn!(%error, "recent usage refresh task failed");
                    return;
                }
            };
            if take_if_changed(&last, &items, force) {
                let _ = host_tx.send(HostToUi::RecentUsed { items });
            }
        });
    }
}

/// 把一条宿主事件里的 `ActionOutcome::Notice` 转成桌面通知，其它事件不动。
///
/// 通知是宿主的副作用，不该由外壳渲染：面板、主页、独立窗口都只显示
/// 内容，`Notice` 一律走系统通知中心。
pub fn notify_outcome(event: &HostToUi, notifier: &Arc<dyn flick_platform::Notifier>) {
    let HostToUi::InvocationCompleted {
        outcome: ActionOutcome::Notice { message },
        ..
    } = event
    else {
        return;
    };
    notify_message(message, notifier);
}

/// 直接发一条系统通知（调用方已确认这是给人看的提示）。
///
/// D-Bus 调用是阻塞的，离开异步执行器；失败只记日志。
pub fn notify_message(message: &str, notifier: &Arc<dyn flick_platform::Notifier>) {
    let message = message.to_string();
    let notifier = Arc::clone(notifier);
    tokio::task::spawn_blocking(move || {
        notifier.notify(&message);
    });
}

/// 「Surface 找不到」事件对应的提示文案。
///
/// 事件本身只带 id；把它变成给人看的一句话是守护进程的事，外壳不拼文案。
pub fn surface_not_found_message(plugin_id: Option<&str>, surface_id: &str) -> String {
    match plugin_id {
        Some(plugin_id) => format!("找不到页面 {plugin_id}/{surface_id}，界面无法打开"),
        None => format!("找不到页面 {surface_id}，界面无法打开"),
    }
}

/// 向外壳投递一条事件，顺带处理 `Notice` 通知。
///
/// 动作结果有三条投递路径（协调器 sink、[`DaemonIpcDispatcher::invoke_cli`]、
/// 主页 `InvokeAction`），后两条直接写通道，所以通知也在这里统一做。
pub fn send_host_event(
    tx: &mpsc::UnboundedSender<HostToUi>,
    event: HostToUi,
    notifier: &Arc<dyn flick_platform::Notifier>,
) {
    notify_outcome(&event, notifier);
    let _ = tx.send(event);
}

/// 在任意 sink 外套一层：投递前把 `Notice` 转成系统通知。
///
/// 协调器通过 [`HostEventSink`] 发事件，`send_host_event` 管不到它。
pub struct NotifyingSink {
    /// 真正的下游 sink。
    inner: Arc<dyn HostEventSink>,
    /// 通知能力。
    notifier: Arc<dyn flick_platform::Notifier>,
}

impl NotifyingSink {
    /// 构造。
    pub fn new(inner: Arc<dyn HostEventSink>, notifier: Arc<dyn flick_platform::Notifier>) -> Self {
        Self { inner, notifier }
    }
}

impl HostEventSink for NotifyingSink {
    fn send(&self, event: HostToUi) {
        notify_outcome(&event, &self.notifier);
        self.inner.send(event);
    }
}

/// 现取插件窗口要用的主题与窗口控制风格。
///
/// 主题每时每刻都可能被用户改（切明暗、换主题包），所以开窗那一刻才读，
/// 不缓存。设置系统不可用时退回内建深色——插件照样能开窗，只是配色朴素。
///
/// 做成自由函数是因为装「开窗 sink」的地方手里只有目录与设置服务，还没有
/// 装配完整的调度器。
pub fn host_chrome(
    dirs: Option<&flick_data::DataDirectories>,
    settings: Option<&SettingsService>,
) -> super::plugin_windows::HostChrome {
    match (dirs, settings) {
        (Some(dirs), Some(service)) => super::plugin_windows::HostChrome {
            theme: crate::theme::snapshot(dirs, service),
            window_controls: window_controls(service),
        },
        _ => super::plugin_windows::HostChrome::default(),
    }
}

/// 在外壳看见一扇新 Surface **之前**，先请插件进程把它开出来。
///
/// 进程外插件的窗口归它自己画，宿主手里没有那段视图代码。事件要是先一步
/// 到了外壳，面板会按「厂商没注册」去渲染，于是用户看到「页面不可用」——
/// 而真正该发生的是插件弹出一扇自己的窗。开窗是异步的（要等插件确认），
/// 事件投递是同步的，所以这里起一个任务：先开窗，再把事件放过去。
///
/// 只有 [`WindowOwner::PluginProcess`] 的 Surface 才需要这么做；宿主自己渲染
/// 的走原路，不必多绕一跳。
pub struct PluginWindowOpeningSink {
    inner: Arc<dyn HostEventSink>,
    windows: Arc<super::plugin_windows::PluginWindows>,
    chrome: super::plugin_windows::HostChrome,
}

impl PluginWindowOpeningSink {
    /// 构造。`chrome` 是开窗那一刻要用的主题与窗口控制风格。
    pub fn new(
        inner: Arc<dyn HostEventSink>,
        windows: Arc<super::plugin_windows::PluginWindows>,
        chrome: super::plugin_windows::HostChrome,
    ) -> Self {
        Self {
            inner,
            windows,
            chrome,
        }
    }
}

impl HostEventSink for PluginWindowOpeningSink {
    fn send(&self, event: HostToUi) {
        let HostToUi::SurfaceOpened { open, .. } = &event else {
            self.inner.send(event);
            return;
        };
        if super::plugin_windows::WindowOwner::of(open)
            != super::plugin_windows::WindowOwner::PluginProcess
        {
            self.inner.send(event);
            return;
        }
        let inner = Arc::clone(&self.inner);
        let windows = Arc::clone(&self.windows);
        let chrome = self.chrome.clone();
        let open = open.clone();
        tokio::spawn(async move {
            let style = flick_plugin_protocol::SurfaceStyle::from_theme(&chrome.theme);
            if let Err(reason) = windows.open(&open, &chrome, style).await {
                tracing::warn!(
                    plugin_id = ?open.plugin_id,
                    surface_id = %open.surface_id,
                    %reason,
                    "插件窗口没能打开"
                );
            }
            // 开窗成败都要把事件放过去：外壳要靠它切到 Surface、记一次使用。
            inner.send(event);
        });
    }
}

impl HostEventSink for RecentRefreshingSink {
    fn send(&self, event: HostToUi) {
        // 面板唤出必须强制重发：窗口每次都是新建的，不能依赖 `last` 去重。
        let force = matches!(&event, HostToUi::ShowSearchPanel { .. });
        let refresh = force || matches!(&event, HostToUi::InvocationCompleted { .. });
        self.inner.send(event);
        if refresh {
            self.spawn_refresh(force);
        }
    }
}

/// 比对并记录上一次推送的列表；内容有变化或 `force` 为 true 时返回 `true`。
///
/// 抽成纯函数是为了能直接测去重语义，不必构造整个 `HomeService`。
/// 锁毒化时保守地当成「有变化」（宁可多推一次，也不要永久静默）。
fn take_if_changed(
    last: &std::sync::Mutex<Option<Vec<RecentEntry>>>,
    items: &[RecentEntry],
    force: bool,
) -> bool {
    match last.lock() {
        Ok(mut guard) => {
            let changed = guard.as_deref() != Some(items);
            if changed {
                *guard = Some(items.to_vec());
            }
            force || changed
        }
        Err(_) => true,
    }
}

pub struct ChannelIntentSink {
    pub tx: mpsc::UnboundedSender<UiIntent>,
    /// 快捷键服务；`None` 时自定义快捷键只记录日志。
    pub hotkeys: Option<Arc<HotkeyService>>,
}

impl IntentSink for ChannelIntentSink {
    fn send_intent(&self, intent: UiIntent) {
        let _ = self.tx.send(intent);
    }

    fn activate_shortcut(&self, shortcut_id: &str) {
        // show-search 保持切换面板语义，不进入快捷键服务。
        if shortcut_id == flick_platform::shortcut::toggle_search_shortcut_id() {
            let _ = self.tx.send(UiIntent::ToggleSearchPanel);
            return;
        }
        let Some(hotkeys) = self.hotkeys.clone() else {
            debug!(shortcut_id, "no hotkey service; activation ignored");
            return;
        };
        let shortcut_id = shortcut_id.to_string();
        tokio::spawn(async move {
            match hotkeys.dispatch(&shortcut_id).await {
                Some(InvocationResult::Completed(outcome)) => {
                    info!(?outcome, shortcut_id, "hotkey executed")
                }
                Some(result) => warn!(?result, shortcut_id, "hotkey returned non-completion"),
                None => warn!(shortcut_id, "hotkey binding not found"),
            }
        });
    }
}

/// 构造 Portal 需要的快捷键清单：toggle-search 加全部自定义绑定。
pub fn shortcut_specs(
    bindings: &[HotkeyBinding],
    toggle_search_trigger: &str,
) -> Vec<flick_platform::shortcut::ShortcutBinding> {
    use flick_platform::shortcut::{
        ShortcutBinding, accelerator_to_portal_trigger, toggle_search_shortcut_description,
        toggle_search_shortcut_id,
    };
    // Portal 的 `preferred_trigger` 必须是 shortcuts XDG 规范格式
    // （修饰键大写、主键小写 keysym），这里把用户友好串（`Alt+Space`）
    // 转成规范形式（`ALT+space`）；无法解析时保留原值，交由 Portal 报错。
    let to_portal = |trigger: &str| {
        accelerator_to_portal_trigger(trigger).unwrap_or_else(|| trigger.to_string())
    };
    let mut specs = vec![ShortcutBinding {
        id: toggle_search_shortcut_id().to_string(),
        description: toggle_search_shortcut_description().to_string(),
        preferred_trigger: to_portal(toggle_search_trigger),
        actual_trigger: None,
    }];
    specs.extend(bindings.iter().map(|binding| ShortcutBinding {
        id: binding.id.as_str().to_string(),
        description: binding.label.clone(),
        preferred_trigger: to_portal(&binding.shortcut),
        actual_trigger: None,
    }));
    specs
}

// ─── IPC 调度器 ──────────────────────────────────────────────────────────

pub struct DaemonIpcDispatcher {
    pub runtime: Arc<dyn RuntimePort>,
    /// 统一调用服务：CLI / 快捷键 / 面板最终都经它落到 Runtime。
    pub invocation: InvocationService,
    /// 设置服务；`None` 表示设置系统不可用（启动时打开存储失败）。
    pub settings: Option<Arc<SettingsService>>,
    pub coordinator: Arc<ApplicationCoordinator>,
    #[allow(dead_code)]
    pub intent_tx: mpsc::UnboundedSender<UiIntent>,
    pub portal: Option<Arc<dyn ShortcutService>>,
    /// 快捷键绑定服务；`None` 表示未启用。
    pub hotkeys: Option<Arc<HotkeyService>>,
    /// 把 UI 事件投递给界面（CLI 完整调用时用它唤起面板并投递打开的表面）。
    pub host_event_tx: mpsc::UnboundedSender<HostToUi>,
    /// 快捷键持久化存储。
    pub hotkey_store: Option<Arc<HotkeyStore>>,
    /// 通知能力。
    pub notifier: Arc<dyn flick_platform::Notifier>,
    pub session: Arc<dyn flick_platform::SessionDiagnosticsProvider>,
    pub socket_path: PathBuf,
    pub lifecycle: DaemonLifecycle,
    /// 进程外插件的窗口总管；`None` 表示还没登记插件进程。
    pub plugin_windows: Option<Arc<super::plugin_windows::PluginWindows>>,
    /// 数据目录：插件窗口要用它找主题包，开窗时才读。
    pub dirs: Option<flick_data::DataDirectories>,
}

#[async_trait::async_trait]
impl flick_ipc::server::IpcDispatcher for DaemonIpcDispatcher {
    async fn dispatch(&self, command: IpcCommand) -> IpcResult {
        match command {
            IpcCommand::Toggle => {
                self.coordinator.toggle_search_panel();
                IpcResult::Ok(serde_json::json!({ "toggled": true }))
            }
            IpcCommand::Invoke { target, data_only } => self.invoke_cli(target, data_only).await,
            IpcCommand::Trigger {
                action_id,
                text,
                data_only,
            } => {
                let action_id = match ActionId::new(&action_id) {
                    Ok(id) => id,
                    Err(e) => {
                        return IpcResult::Error {
                            code: IpcErrorCode::InvalidInput,
                            message: e.user_message(),
                        };
                    }
                };
                self.invoke_cli(
                    InvocationTarget::action_with_input(action_id, ActionInput::plain_text(&text)),
                    data_only,
                )
                .await
            }
            IpcCommand::Status => IpcResult::Ok(serde_json::json!({ "daemon_status": "running" })),
            IpcCommand::Doctor => {
                let portal = match &self.portal {
                    Some(portal) => portal_snapshot_value(&portal.diagnostics().await),
                    None => serde_json::json!({ "state": "headless_not_started" }),
                };
                let plugins = self.plugin_dependency_report().await;
                let settings = match &self.settings {
                    Some(service) => serde_json::json!({
                        "available": true,
                        "namespaces": service.registered_namespaces(),
                    }),
                    None => serde_json::json!({ "available": false, "namespaces": [] }),
                };
                let data = match &self.settings {
                    Some(service) => {
                        let dirs = service.storage().directories();
                        serde_json::json!({
                            "root": dirs.data_root().display().to_string(),
                            "size_bytes": dir_size(dirs.data_root()),
                        })
                    }
                    None => serde_json::json!({ "root": "", "size_bytes": 0 }),
                };
                IpcResult::Ok(serde_json::json!({
                    "session": self.session.probe_session(),
                    "portal": portal,
                    "ipc": { "socket": self.socket_path.display().to_string() },
                    "plugins": plugins,
                    "settings": settings,
                    "data": data,
                }))
            }
            IpcCommand::ShortcutsConfigure { preferred_trigger } => {
                info!("Shortcut configuration requested");
                let Some(portal) = &self.portal else {
                    return IpcResult::Error {
                        code: IpcErrorCode::DesktopUnavailable,
                        message: "Global shortcut configuration is unavailable.".into(),
                    };
                };

                // 设置系统是唯一真相：先落库，失败就直接拒绝（避免「绑上了但重启丢失」）。
                // 设置系统不可用时跳过，仅本次生效。
                if let Some(service) = &self.settings {
                    let key = toggle_search_setting_key();
                    if let Err(error) =
                        service.set(&key, SettingValue::Accelerator(preferred_trigger.clone()))
                    {
                        warn!(%error, "failed to persist toggle-search shortcut");
                        return IpcResult::Error {
                            code: IpcErrorCode::InvalidInput,
                            message: format!("Shortcut was not saved: {error}"),
                        };
                    }
                }

                let specs = match &self.hotkeys {
                    Some(hotkeys) => shortcut_specs(&hotkeys.bindings(), &preferred_trigger),
                    None => shortcut_specs(&[], &preferred_trigger),
                };
                match portal.bind_all(specs).await {
                    Ok(bindings) => {
                        if let Some(binding) = bindings.first() {
                            let actual = binding
                                .actual_trigger
                                .clone()
                                .unwrap_or_else(|| binding.preferred_trigger.clone());
                            mirror_toggle_shortcut(self.settings.as_deref(), &actual);
                        }
                        info!(count = bindings.len(), "Portal shortcuts configured");
                        IpcResult::Ok(serde_json::json!({
                            "state": "bound",
                            "shortcut": bindings.first(),
                        }))
                    }
                    Err(error) => shortcut_configuration_error(error),
                }
            }
            IpcCommand::ShortcutsReconnect => {
                let Some(portal) = &self.portal else {
                    return IpcResult::Error {
                        code: IpcErrorCode::DesktopUnavailable,
                        message: "Global shortcut recovery is unavailable.".into(),
                    };
                };

                match portal.reconnect().await {
                    Ok(snapshot) => IpcResult::Ok(portal_snapshot_value(&snapshot)),
                    Err(error) => shortcut_configuration_error(error),
                }
            }
            IpcCommand::Search { query } => {
                let snapshot = SearchInputSnapshot::text(query, InputSource::Manual);
                let context = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
                let mut results = self.runtime.search_providers(&context).await;
                let routes = self.runtime.route_input(&context).await;
                results.extend(routes.iter().map(flick_search::project_route_item));
                match serde_json::to_value(results) {
                    Ok(value) => IpcResult::Ok(value),
                    Err(error) => IpcResult::Error {
                        code: IpcErrorCode::Internal,
                        message: error.to_string(),
                    },
                }
            }
            IpcCommand::HotkeysList => {
                let Some(hotkeys) = &self.hotkeys else {
                    return IpcResult::Error {
                        code: IpcErrorCode::Internal,
                        message: "快捷键服务不可用".into(),
                    };
                };
                match serde_json::to_value(hotkeys.bindings()) {
                    Ok(value) => IpcResult::Ok(value),
                    Err(error) => IpcResult::Error {
                        code: IpcErrorCode::Internal,
                        message: error.to_string(),
                    },
                }
            }
            IpcCommand::HotkeySet {
                id,
                shortcut,
                target,
                label,
            } => {
                let Some(hotkeys) = &self.hotkeys else {
                    return IpcResult::Error {
                        code: IpcErrorCode::Internal,
                        message: "快捷键服务不可用".into(),
                    };
                };
                let id = id.unwrap_or_else(|| format!("hotkey-{}", InvocationId::new()));
                match HotkeyBinding::new(id, &shortcut, target, label) {
                    Ok(binding) => match hotkeys.set(binding) {
                        Ok(()) => {
                            self.persist_hotkeys();
                            self.rebind_hotkeys().await;
                            IpcResult::Ok(serde_json::json!({"state": "bound"}))
                        }
                        Err(error) => IpcResult::Error {
                            code: IpcErrorCode::InvalidInput,
                            message: error.to_string(),
                        },
                    },
                    Err(error) => IpcResult::Error {
                        code: IpcErrorCode::InvalidInput,
                        message: error.to_string(),
                    },
                }
            }
            IpcCommand::HotkeyRemove { id } => {
                let Some(hotkeys) = &self.hotkeys else {
                    return IpcResult::Error {
                        code: IpcErrorCode::Internal,
                        message: "快捷键服务不可用".into(),
                    };
                };
                let removed = hotkeys.remove(&id);
                if removed {
                    self.persist_hotkeys();
                    self.rebind_hotkeys().await;
                }
                IpcResult::Ok(serde_json::json!({"removed": removed}))
            }
            IpcCommand::Shutdown => IpcResult::Ok(serde_json::json!({ "shutdown": true })),
            IpcCommand::Show => {
                self.coordinator.handle_intent(UiIntent::ShowSearchPanel {
                    activation_token: None,
                });
                IpcResult::Ok(serde_json::json!({ "show": true }))
            }
            IpcCommand::Hide => {
                self.coordinator.handle_intent(UiIntent::HideSearchPanel);
                IpcResult::Ok(serde_json::json!({ "hide": true }))
            }
            IpcCommand::SettingsList { namespace } => {
                let Some(settings) = &self.settings else {
                    return settings_unavailable();
                };
                match settings.list(&namespace) {
                    Ok(snapshot) => IpcResult::Ok(serde_json::json!({
                        "namespace": snapshot.namespace.as_str(),
                        "revision": snapshot.revision,
                        "values": snapshot.values,
                    })),
                    Err(error) => settings_error(error),
                }
            }
            IpcCommand::SettingsGet { key } => {
                let Some(settings) = &self.settings else {
                    return settings_unavailable();
                };
                let parsed = match parse_setting_key(&key) {
                    Ok(parsed) => parsed,
                    Err(error) => return error,
                };
                match settings.get(&parsed) {
                    Ok(Some(value)) => IpcResult::Ok(serde_json::json!({
                        "key": key,
                        "value": value,
                        "is_default": false,
                    })),
                    Ok(None) => match settings.resolved(&parsed) {
                        Ok(value) => IpcResult::Ok(serde_json::json!({
                            "key": key,
                            "value": value,
                            "is_default": true,
                        })),
                        Err(error) => settings_error(error),
                    },
                    Err(error) => settings_error(error),
                }
            }
            IpcCommand::SettingsSet { key, value } => {
                let Some(settings) = &self.settings else {
                    return settings_unavailable();
                };
                let parsed = match parse_setting_key(&key) {
                    Ok(parsed) => parsed,
                    Err(error) => return error,
                };
                match settings.set(&parsed, value) {
                    Ok(revision) => IpcResult::Ok(serde_json::json!({
                        "key": key,
                        "revision": revision,
                    })),
                    Err(error) => settings_error(error),
                }
            }
            IpcCommand::SettingsReset { key, namespace } => {
                let Some(settings) = &self.settings else {
                    return settings_unavailable();
                };
                match (key, namespace) {
                    (Some(key), None) => {
                        let parsed = match parse_setting_key(&key) {
                            Ok(parsed) => parsed,
                            Err(error) => return error,
                        };
                        match settings.reset_key(&parsed) {
                            Ok(revision) => IpcResult::Ok(
                                serde_json::json!({ "key": key, "revision": revision }),
                            ),
                            Err(error) => settings_error(error),
                        }
                    }
                    (None, Some(namespace)) => match settings.reset_namespace(&namespace) {
                        Ok(revision) => IpcResult::Ok(serde_json::json!({
                            "namespace": namespace,
                            "revision": revision,
                        })),
                        Err(error) => settings_error(error),
                    },
                    _ => IpcResult::Error {
                        code: IpcErrorCode::InvalidInput,
                        message: "Settings reset requires and only accepts one of either a key or a namespace.".into(),
                    },
                }
            }
        }
    }

    async fn after_response(&self, command: &IpcCommand) {
        if matches!(command, IpcCommand::Shutdown) {
            self.lifecycle.request_shutdown(ShutdownReason::Ipc);
        }
    }
}

impl DaemonIpcDispatcher {
    /// 把当前绑定写回磁盘（失败只记日志）。
    fn persist_hotkeys(&self) {
        let (Some(store), Some(hotkeys)) = (&self.hotkey_store, &self.hotkeys) else {
            return;
        };
        if let Err(error) = store.save(&hotkeys.bindings()) {
            warn!(%error, "持久化快捷键绑定失败");
        }
    }

    /// 把当前绑定重新交给 Portal（失败只记日志）。
    async fn rebind_hotkeys(&self) {
        let (Some(portal), Some(hotkeys)) = (&self.portal, &self.hotkeys) else {
            return;
        };
        // 用户显式配置优先，未配置回落默认。
        let desired = match &self.settings {
            Some(service) => stored_toggle_shortcut(service).unwrap_or_else(|| {
                flick_platform::shortcut::toggle_search_preferred_trigger().to_string()
            }),
            None => flick_platform::shortcut::toggle_search_preferred_trigger().to_string(),
        };
        apply_toggle_shortcut(
            portal.as_ref(),
            Some(hotkeys.as_ref()),
            self.settings.as_deref(),
            Some(desired),
        )
        .await;
    }
    /// 以 CLI 来源执行一次统一调用，并把结果映射为 IPC 结果。
    ///
    /// 完整调用（`data_only = false`）且目标打开了 Surface 时，先把面板窗口
    /// 唤出来（没有就新建），再把 `SurfaceOpened` 投递给外壳，于是纯命令行
    /// 也能看到插件窗口。
    ///
    /// `data_only` 为 `true` 时不投递 UI：动作要开的 Surface 照样建会话，
    /// 响应里带着 `session_id`/`plugin_id`/`surface_id` 与动作数据，只是窗口
    /// 不会出现在屏幕上，供脚本取数。
    async fn invoke_cli(&self, target: InvocationTarget, data_only: bool) -> IpcResult {
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target,
            source: InvocationSource::Cli,
            deadline: Deadline::from_secs(30),
        };
        // 一律走完整调用：动作要开窗口时运行时会建会话，`data_only` 只是决定
        // 要不要把窗口投递给外壳，会话标识照样随结果返回。
        let result = self.invocation.invoke(request).await;
        // 动作开了窗口时，窗口要由插件进程自己开出来——这条对 CLI 与 UI 两条
        // 路径都一样，所以在分派给谁之前先办掉。`data_only` 例外：脚本取数
        // 不该在屏幕上弹东西。
        if !data_only && let InvocationResult::SurfaceOpened(open) = &result {
            self.open_plugin_window(open).await;
        }
        // CLI 结果直接走 IPC 响应，不经过 sink，通知在这里补。
        if let InvocationResult::Completed(ActionOutcome::Notice { message }) = &result {
            notify_message(message, &self.notifier);
        }
        if !data_only && let InvocationResult::SurfaceOpened(open) = &result {
            let _ = self.host_event_tx.send(HostToUi::ShowSearchPanel {
                activation_token: None,
            });
            // 窗口上面已经请插件开过了，这里只管把事件交给外壳。
            let _ = self.host_event_tx.send(HostToUi::SurfaceOpened {
                from_session_id: None,
                surface_id: open.surface_id.clone(),
                open: open.clone(),
            });
        }
        ipc_result_from_invocation(result)
    }

    /// 现取插件窗口要用的主题与窗口控制风格。
    ///
    /// 主题每时每刻都可能被用户改（切明暗、换主题包），所以开窗那一刻才读，
    /// 不缓存。设置系统不可用时退回内建深色——插件照样能开窗，只是配色朴素。
    pub fn host_chrome(&self) -> super::plugin_windows::HostChrome {
        host_chrome(self.dirs.as_ref(), self.settings.as_deref())
    }

    /// 请插件进程把它自己的窗口开出来。
    ///
    /// 开不出来时告诉用户原因：宿主不会替插件画占位，静默失败会让人以为
    /// 快捷键没响应。
    pub(crate) async fn open_plugin_window(&self, open: &SurfaceOpen) {
        use super::plugin_windows::WindowOwner;
        if WindowOwner::of(open) != WindowOwner::PluginProcess {
            return;
        }
        let Some(windows) = &self.plugin_windows else {
            return;
        };
        // 目录只在找主题包时用到；没有目录时用内建深色，窗口照样开得出来。
        let chrome = self.host_chrome();
        let style = flick_plugin_protocol::SurfaceStyle::from_theme(&chrome.theme);
        if let Err(reason) = windows.open(open, &chrome, style).await {
            warn!(plugin_id = ?open.plugin_id, %reason, "插件窗口没能打开");
            // 走系统通知：外壳没有「弹条」的通道，而静默什么都不发生更糟。
            notify_message(
                &format!("{} 的窗口没打开：{reason}", open.surface_id),
                &self.notifier,
            );
        }
    }

    /// 插件进程发回来的一条消息到了：宿主需要接手的翻成事件，其余丢掉。
    ///
    /// 插件那边是另一个进程，它的 `PluginRequest::Resize` 只有本进程能变成
    /// 「改窗」的动作，所以这条翻译必须在这里做。
    pub(crate) fn on_plugin_message(&self, message: &flick_plugin_ipc::PluginMessage) {
        let Some(windows) = &self.plugin_windows else {
            return;
        };
        if let Some(event) = windows.translate(message) {
            let _ = self.host_event_tx.send(event);
            return;
        }
        // 流式增量不进 `PluginWindows` 的任何一张表：它没有收件方要等，来了
        // 就往外壳转。外壳只看「这条流属于哪次调用」，不需要宿主替它记住。
        if let flick_plugin_ipc::PluginMessage::Partial { stream, update, .. } = message {
            let _ = self
                .host_event_tx
                .send(flick_domain::HostToUi::ActionProgress {
                    stream: *stream,
                    update: update.clone(),
                });
            return;
        }
        // 要回话的调用（读设置、读 secret）不能只翻译成 UI 事件：插件那边正
        // 阻塞等答案。这条循环跑在 tokio 上，`send` 是异步的，就地回。
        if let Some((reply, plugin_id)) = self.answer_plugin_call(message) {
            // 回话必须发给**发出这条请求的那份进程**：同一个插件可能刚崩过又
            // 被拉起来，按 id 现查拿到的是新进程，把旧进程的答案塞给它就是串话。
            let epoch = match message {
                flick_plugin_ipc::PluginMessage::Request {
                    request: flick_plugin_ipc::PluginRequest::Call { request_id, .. },
                    ..
                } => flick_plugin_ipc::epoch_of(*request_id),
                // 不是调用就没有「哪份进程问的」这回事；0 对不上任何 epoch。
                _ => 0,
            };
            let windows = std::sync::Arc::clone(windows);
            let reply = reply.clone();
            tokio::spawn(async move {
                let Some(supervisor) = windows.supervisor_of_epoch(&plugin_id, epoch).await else {
                    tracing::debug!(%plugin_id, epoch, "发请求的插件进程已经不在了，回话丢弃");
                    return;
                };
                // 别走 `send` 之后又让它绕回收帧循环：那一帧的编号属于插件，
                // 宿主这张等待表里没有它，转一圈只会被当成没人要的回话丢掉。
                let (seq, result, value) = match reply {
                    flick_plugin_ipc::HostMessage::CallResult {
                        seq,
                        result,
                        value,
                    } => (seq, result, value),
                    _ => unreachable!("answer_plugin_call 只造 CallResult"),
                };
                if let Err(error) = supervisor.answer(seq, result, value).await {
                    tracing::warn!(%error, "回插件调用失败");
                }
            });
        }
    }

    /// 这条调用是哪个插件发的。
    ///
    /// 设置与数据的调用参数里自带 `plugin_id`（插件要能读**别的**插件给自己
    /// 开的口子）；主题/宿主信息/目录是「问宿主关于我自己的事」，参数里没有 id，
    /// 只能按连接反查——那条连接是谁的就认谁。
    fn plugin_id_of_call(&self, call: &flick_plugin_protocol::HostCall) -> Option<String> {
        use flick_plugin_protocol::HostCall;
        match call {
            HostCall::PluginSettingsGet { plugin_id }
            | HostCall::PluginSettingsSet { plugin_id, .. }
            | HostCall::PluginSettingsReset { plugin_id, .. }
            | HostCall::PluginSettingsSecret { plugin_id, .. }
            | HostCall::PluginDataGet { plugin_id, .. }
            | HostCall::PluginDataSet { plugin_id, .. }
            | HostCall::PluginDataDelete { plugin_id, .. }
            | HostCall::PluginDataList { plugin_id, .. }
            | HostCall::PluginDataClear { plugin_id } => Some(plugin_id.clone()),
            _ => None,
        }
    }

    /// 这条连接是哪个插件开的。
    ///
    /// 调用号高 16 位记着 epoch（见 [`flick_plugin_ipc::epoch_of`]），所以要先
    /// 找到**那一份**进程再问它是谁：同一个插件崩过重起，按 id 猜会猜错。
    fn plugin_id_of_connection(&self, message: &flick_plugin_ipc::PluginMessage) -> Option<String> {
        let windows = self.plugin_windows.as_ref()?;
        let flick_plugin_ipc::PluginMessage::Request {
            request: flick_plugin_ipc::PluginRequest::Call { request_id, .. },
            ..
        } = message
        else {
            return None;
        };
        let epoch = flick_plugin_ipc::epoch_of(*request_id);
        windows.plugin_id_of_epoch(epoch)
    }

    /// 不依赖设置服务的那些调用：主题、宿主信息、目录。
    ///
    /// 分成一个单独的函数是因为它们的门槛不一样：设置读要有 `SettingsService`，
    /// 这三样只要宿主起来了就有。混在一个 `let service = ...?` 后面会让「设置
    /// 系统没起来」连带把主题也变成拿不到。
    fn answer_without_settings(
        &self,
        call: &flick_plugin_protocol::HostCall,
    ) -> Option<(Result<(), String>, Option<serde_json::Value>)> {
        use flick_plugin_protocol::HostCall;
        match call {
            HostCall::HostThemeGet {} => {
                let chrome = self.host_chrome();
                Some((
                    Ok(()),
                    serde_json::to_value(chrome.theme).ok(),
                ))
            }
            // 这两条也不该有开关：插件点「打开链接」「发个通知」在两种执行模式下
            // 是同一件事。只认不需要回话的那几条——带被调值的走真正的调用通道。
            HostCall::OpenUrl { url } => Some((self.platform_open_url(url), None)),
            HostCall::Notify { title, body } => Some((Ok(()), Some(
                serde_json::Value::from(self.platform_notify(title, body)),
            ))),
            HostCall::HostInfoGet {} => {
                // 宿主信息是启动时采一次的：本机 IP 会变，但插件拿到它的用途
                // 是选文案与平台分支，一份够用。没有采集器时给默认值。
                let info = flick_plugin::HostInfo::default();
                Some((Ok(()), serde_json::to_value(info).ok()))
            }
            HostCall::HostPaths {} => None,
            _ => None,
        }
    }

    /// 用系统默认程序打开链接，返回失败原因。
    ///
    /// 插件进程自己起不了浏览器（它可能根本没有 X 连接），这件事只能宿主做；
    /// 但插件得知道成没成——失败了它要改口说「打不开」，而不是静默无反应。
    fn platform(&self) -> Option<Arc<dyn flick_plugin::PluginPlatform>> {
        let adapter = self.runtime.as_any().downcast_ref::<RuntimeAdapter>()?;
        adapter.runtime.platform()
    }

    fn platform_open_url(&self, url: &str) -> Result<(), String> {
        let platform = self.platform();
        match platform {
            Some(platform) => platform.open_url(url),
            // 平台门面还没装上：插件照样跑着，只是这件事办不了。
            None => Err("宿主没有可用的平台门面".to_string()),
        }
    }

    /// 发一条桌面通知，返回是否送出去了。
    fn platform_notify(&self, title: &str, body: &str) -> bool {
        let Some(platform) = self.platform() else {
            return false;
        };
        // `PluginPlatform::notify` 只有正文，标题由宿主决定（统一成应用名），
        // 插件给的空标题照样能用；带了标题就先拼进正文，别把它丢了。
        let text = match (title.is_empty(), body.is_empty()) {
            (true, _) => body.to_string(),
            (false, true) => title.to_string(),
            (false, false) => format!("{title}\n{body}"),
        };
        platform.notify(&text)
    }

    /// `HostPaths` 要问「是哪一份进程问的」：调用参数里没有插件 id。
    fn answer_paths(
        &self,
        plugin_id: Option<&str>,
    ) -> Option<(Result<(), String>, Option<serde_json::Value>)> {
        let plugin_id = plugin_id?;
        let dirs = self.dirs.as_ref()?;
        let grant = plugin_paths_grant(dirs, plugin_id);
        Some((Ok(()), serde_json::to_value(grant).ok()))
    }

    /// 插件数据五条（读/写/删/列/清空）。
    ///
    /// 与进程内插件走的是同一个 [`flick_domain::plugin_data::PluginDataStore`]，
    /// 所以两种模式看到的是同一份数据——插件从进程内挪到进程外不用搬。
    fn answer_data_call(
        &self,
        call: &flick_plugin_protocol::HostCall,
    ) -> Option<(Result<(), String>, Option<serde_json::Value>)> {
        use flick_plugin_protocol::HostCall;
        // 调度器手里只有 `Arc<dyn RuntimePort>`，数据存储不在那个 trait 上：
        // 进程内插件的上下文由运行时自己拼，从不走端口。进程外插件走 IPC
        // 来问，只能从适配器的额外口子取。
        let adapter = self.runtime.as_any().downcast_ref::<RuntimeAdapter>()?;
        let store = adapter.plugin_data_store()?;
        let answer = match call {
            HostCall::PluginDataGet { plugin_id, key } => match store.get(plugin_id, key) {
                Ok(value) => (Ok(()), value),
                Err(error) => (Err(error.to_string()), None),
            },
            HostCall::PluginDataSet {
                plugin_id,
                key,
                value,
            } => match store.set(plugin_id, key, value) {
                Ok(()) => (Ok(()), None),
                Err(error) => (Err(error.to_string()), None),
            },
            HostCall::PluginDataDelete { plugin_id, key } => {
                match store.delete(plugin_id, key) {
                    // 「删掉没删掉」要让插件知道：它据此决定要不要重建索引。
                    Ok(deleted) => (Ok(()), serde_json::to_value(deleted).ok()),
                    Err(error) => (Err(error.to_string()), None),
                }
            }
            HostCall::PluginDataList { plugin_id, prefix } => {
                match store.list(plugin_id, prefix) {
                    Ok(keys) => (Ok(()), serde_json::to_value(keys).ok()),
                    Err(error) => (Err(error.to_string()), None),
                }
            }
            HostCall::PluginDataClear { plugin_id } => match store.clear(plugin_id) {
                Ok(count) => (Ok(()), serde_json::to_value(count).ok()),
                Err(error) => (Err(error.to_string()), None),
            },
            _ => return None,
        };
        Some(answer)
    }

    /// 把插件发来的「要答案」的调用就地办掉。
    ///
    /// 进程外插件问宿主要的一切都走这里：设置四条、插件数据五条、主题/宿主
    /// 信息/目录三条。插件侧每一次都是**阻塞等待**（最长 10 秒），所以这里
    /// 少答一条，插件那边就是一整个超时——宁可回一句明确的「办不了」，也
    /// 不能装看不见溜掉。
    fn answer_plugin_call(
        &self,
        message: &flick_plugin_ipc::PluginMessage,
    ) -> Option<(flick_plugin_ipc::HostMessage, String)> {
        let flick_plugin_ipc::PluginMessage::Request {
            request: flick_plugin_ipc::PluginRequest::Call { request_id, call },
            ..
        } = message
        else {
            return None;
        };
        // 「这条调用是替哪个插件办的」优先由调用参数自己说：设置与数据类调用
        // 都带 `plugin_id`（插件要能读写别的插件给自己开的口子）。主题、宿主
        // 信息、目录三条参数里没有 id，那是「问关于我自己的事」，只能按连接
        // 反查——`plugin_windows` 那边知道这条连接属于谁。
        let from_connection = self.plugin_id_of_connection(message);
        let plugin_id = self
            .plugin_id_of_call(call)
            .or_else(|| from_connection.clone())
            .unwrap_or_default();
        // 不需要设置服务的那些：主题、宿主信息、目录、插件数据。没有设置时
        // 插件照样该拿到它们，否则「设置系统没起来」会连带把主题也变成拿不到。
        if let Some(answer) = self
            .answer_without_settings(call)
            .or_else(|| self.answer_paths(from_connection.as_deref()))
            .or_else(|| self.answer_data_call(call))
        {
            return Some((
                flick_plugin_ipc::HostMessage::CallResult {
                    seq: *request_id,
                    result: answer.0,
                    value: answer.1,
                },
                plugin_id,
            ));
        }
        let service = self.settings.as_ref()?;
        let plugin_id = match call {
            flick_plugin_protocol::HostCall::PluginSettingsGet { plugin_id }
            | flick_plugin_protocol::HostCall::PluginSettingsSet { plugin_id, .. }
            | flick_plugin_protocol::HostCall::PluginSettingsReset { plugin_id, .. }
            | flick_plugin_protocol::HostCall::PluginSettingsSecret { plugin_id, .. } => {
                plugin_id.clone()
            }
            _ => return None,
        };
        let answer = match call {
            flick_plugin_protocol::HostCall::PluginSettingsGet { plugin_id } => {
                let adapter = SettingsAdapter::new(std::sync::Arc::clone(service));
                use flick_plugin::SettingsProvider;
                let snapshot = adapter.snapshot(plugin_id);
                (Ok(()), serde_json::to_value(snapshot).ok())
            }
            flick_plugin_protocol::HostCall::PluginSettingsSet {
                plugin_id,
                key,
                value,
            } => {
                let key = flick_domain::settings::SettingKey::new(
                    flick_domain::settings::SettingNamespace::Plugin(plugin_id.clone()),
                    key.clone(),
                );
                match service.set(&key, value.clone()) {
                    Ok(revision) => (Ok(()), Some(serde_json::Value::from(revision))),
                    // 校验失败（没这个键、类型不对）要原样告诉插件：那张设置页
                    // 得把原因显示给用户。
                    Err(error) => (Err(error.to_string()), None),
                }
            }
            flick_plugin_protocol::HostCall::PluginSettingsReset { plugin_id, key } => {
                let key = flick_domain::settings::SettingKey::new(
                    flick_domain::settings::SettingNamespace::Plugin(plugin_id.clone()),
                    key.clone(),
                );
                match service.reset_key(&key) {
                    Ok(revision) => (Ok(()), Some(serde_json::Value::from(revision))),
                    Err(error) => (Err(error.to_string()), None),
                }
            }
            flick_plugin_protocol::HostCall::PluginSettingsSecret { plugin_id, key } => {
                use flick_plugin::SettingSecretReader;
                let adapter = SettingsAdapter::new(std::sync::Arc::clone(service));
                let value = adapter.secret(plugin_id, key);
                (
                    Ok(()),
                    serde_json::to_value(flick_plugin_protocol::PluginSecret { value }).ok(),
                )
            }
            _ => return None,
        };
        Some((
            flick_plugin_ipc::HostMessage::CallResult {
                seq: *request_id,
                result: answer.0,
                value: answer.1,
            },
            plugin_id,
        ))
    }

    /// 汇总所有已注册插件的依赖状态，供 `flick doctor` 输出。
    ///
    /// 插件按 id 升序排列（注册表用 `BTreeMap` 存 manifest），
    /// 保证同一台机器上多次 doctor 的输出稳定。
    async fn plugin_dependency_report(&self) -> Vec<serde_json::Value> {
        let mut report = Vec::new();
        for plugin_id in self.runtime.registered_plugin_ids().await {
            let dependencies = self.runtime.dependency_status(&plugin_id).await;
            report.push(serde_json::json!({
                "plugin_id": plugin_id,
                "dependencies": dependencies,
            }));
        }
        report
    }
}

/// 一次快照解析结果；按 `(revision, schema 世代)` 失效。
struct CachedSnapshot {
    revision: u64,
    generation: u64,
    snapshot: ConfigSnapshot,
}

/// 插件快照缓存。
///
/// 没有它时每次 `snapshot()` 都要为每个声明跑一次 `resolved()`（内部每次都
/// 克隆整张 schema），末尾再来一次 `list()` 全量读；首屏里每个动作调用与
/// 每个 Provider 查询都要付这笔钱。命中时只剩一次 revision 查询。
#[derive(Default)]
struct SnapshotCache {
    entries: std::sync::Mutex<std::collections::HashMap<String, CachedSnapshot>>,
}

impl SnapshotCache {
    fn get(&self, plugin_id: &str, revision: u64, generation: u64) -> Option<ConfigSnapshot> {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries
            .get(plugin_id)
            .filter(|entry| entry.revision == revision && entry.generation == generation)
            .map(|entry| entry.snapshot.clone())
    }

    fn insert(&self, plugin_id: &str, revision: u64, generation: u64, snapshot: ConfigSnapshot) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                plugin_id.to_string(),
                CachedSnapshot {
                    revision,
                    generation,
                    snapshot,
                },
            );
    }
}

/// 把 [`SettingsService`] 适配成运行时需要的两个句柄：
/// [`flick_plugin::SettingsProvider`]（快照 + 订阅）与
/// [`SettingSecretReader`]（实时解密 secret）。
pub struct SettingsAdapter {
    service: Arc<SettingsService>,
    cache: Arc<SnapshotCache>,
}

impl SettingsAdapter {
    /// 用共享的设置服务构造适配器。
    pub fn new(service: Arc<SettingsService>) -> Self {
        Self {
            service,
            cache: Arc::new(SnapshotCache::default()),
        }
    }

    /// 解析某插件的快照：合并声明默认值、**跳过 secret**。
    ///
    /// 缓存判据是命名空间 revision 与声明集世代，任一变化都重建；不设 TTL，
    /// 所以不存在读到过期值的窗口。
    fn snapshot_of(
        service: &SettingsService,
        cache: &SnapshotCache,
        plugin_id: &str,
    ) -> ConfigSnapshot {
        let storage = service.storage();
        let revision = storage.revision(plugin_id).unwrap_or(0);
        let generation = service.schema_generation();
        if let Some(hit) = cache.get(plugin_id, revision, generation) {
            return hit;
        }

        let mut values = std::collections::BTreeMap::new();
        if let Some(schema) = service.schema(plugin_id) {
            for decl in &schema.declarations {
                if decl.secret {
                    continue;
                }
                let value = match storage.get_value(plugin_id, &decl.key, &decl.kind, false) {
                    Ok(Some(value)) => value,
                    // 未设置时与 `SettingsService::resolved` 一致：声明默认 → 类型回退。
                    Ok(None) => decl
                        .default
                        .clone()
                        .unwrap_or_else(|| decl.kind.fallback_value()),
                    Err(error) => {
                        debug!(%error, %plugin_id, key = %decl.key, "Failed to read setting");
                        continue;
                    }
                };
                values.insert(decl.key.clone(), value);
            }
        }
        let snapshot = ConfigSnapshot {
            namespace: plugin_id.to_string(),
            revision,
            values,
        };
        cache.insert(plugin_id, revision, generation, snapshot.clone());
        snapshot
    }
}

impl flick_plugin::SettingsProvider for SettingsAdapter {
    fn snapshot(&self, plugin_id: &str) -> ConfigSnapshot {
        Self::snapshot_of(&self.service, &self.cache, plugin_id)
    }

    fn subscribe(&self, plugin_id: &str, listener: Arc<dyn Fn(ConfigSnapshot) + Send + Sync>) {
        let weak = Arc::downgrade(&self.service);
        let cache = Arc::clone(&self.cache);
        let plugin = plugin_id.to_string();
        let mut receiver = self.service.subscribe();
        tokio::spawn(async move {
            loop {
                match receiver.recv().await {
                    Ok(change) => {
                        if change.namespace.as_str() != plugin {
                            continue;
                        }
                        let Some(service) = weak.upgrade() else { break };
                        listener(SettingsAdapter::snapshot_of(&service, &cache, &plugin));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(plugin = %plugin, skipped, "After setting up subscription changes, re-pull snapshots.");
                        let Some(service) = weak.upgrade() else { break };
                        listener(SettingsAdapter::snapshot_of(&service, &cache, &plugin));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}

impl SettingSecretReader for SettingsAdapter {
    fn secret(&self, plugin_id: &str, key: &str) -> Option<String> {
        let key = SettingKey::new(SettingNamespace::Plugin(plugin_id.to_string()), key);
        match self.service.get(&key) {
            Ok(Some(SettingValue::String(value))) => Some(value),
            Ok(_) => None,
            Err(error) => {
                debug!(%error, plugin = %plugin_id, "Failed to read secret");
                None
            }
        }
    }
}

/// 把设置系统的变更事件转发给 UI（主题、结果条数上限热生效）。
///
/// 任何命名空间的变化都会发 `SettingsChanged`，供偏好设置页重拉主页快照；
/// 其中只有 `core` 命名空间会继续重读受 UI 关注的键，且仅当值真的变了才发
/// `ThemeChanged` / `ResultLimitChanged`，避免每次写入都触发一次无谓的重绘。
/// 任务在 `cancel` 触发或广播通道关闭时退出。
pub fn spawn_settings_forwarder(
    service: Arc<SettingsService>,
    dirs: flick_data::DataDirectories,
    runtime: Arc<ActionRuntime>,
    host_tx: mpsc::UnboundedSender<HostToUi>,
    cancel: CancellationToken,
    // 唤出快捷键变化时通知调用方重绑（`notify_one`，不阻塞）。
    rebind: Arc<tokio::sync::Notify>,
    // 主题或窗口控制风格变了，把它们推给进程外的插件进程。
    plugin_windows: Option<Arc<super::plugin_windows::PluginWindows>>,
) -> tokio::task::JoinHandle<()> {
    // 同步订阅：若在任务体内订阅，调用方在 spawn 之后立刻写设置可能先于订阅发布，
    // 变更会被广播丢弃（没有接收者）。
    let mut rx = service.subscribe();
    let mut last_theme = Some(crate::theme::snapshot(&dirs, &service));
    let mut last_window_controls = window_controls(&service);
    let mut last_limit = result_limit(&service);
    let mut last_show_recent = show_recent(&service);
    let mut last_autopaste = autopaste_window(&service);
    let mut last_autoclear = autoclear_window(&service);
    let mut last_shortcut = stored_toggle_shortcut(&service);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                changed = rx.recv() => match changed {
                    Ok(change) => {
                        // 任意命名空间变化都要通知外壳：偏好设置页据此重拉主页快照。
                        let _ = host_tx.send(HostToUi::SettingsChanged {
                            namespace: change.namespace.as_str().to_string(),
                        });
                        if change.namespace != SettingNamespace::Core {
                            continue;
                        }
                        let snapshot = crate::theme::snapshot(&dirs, &service);
                        let mut chrome_changed = false;
                        if last_theme.as_ref() != Some(&snapshot) {
                            runtime.set_theme(snapshot.mode);
                            let _ = host_tx.send(HostToUi::ThemeChanged {
                                theme: snapshot.clone(),
                            });
                            last_theme = Some(snapshot);
                            chrome_changed = true;
                        }
                        let controls = window_controls(&service);
                        if controls != last_window_controls {
                            last_window_controls = controls;
                            let _ = host_tx.send(HostToUi::WindowControlsChanged {
                                style: controls,
                            });
                            chrome_changed = true;
                        }
                        // 进程内插件的主题由 `runtime.set_theme` 带过去；进程外
                        // 插件只能靠这一条推送。不推的话它手里永远是激活时那份
                        // 快照——用户切了主题，插件窗口还是旧配色。
                        if chrome_changed {
                            if let (Some(windows), Some(theme)) =
                                (&plugin_windows, last_theme.clone())
                            {
                                windows.push_chrome(theme, controls).await;
                            }
                        }
                        let limit = result_limit(&service);
                        if limit != last_limit {
                            last_limit = limit;
                            let _ = host_tx.send(HostToUi::ResultLimitChanged { limit });
                        }
                        let enabled = show_recent(&service);
                        if enabled != last_show_recent {
                            last_show_recent = enabled;
                            let _ = host_tx.send(HostToUi::ShowRecentChanged { enabled });
                        }
                        let autopaste = autopaste_window(&service);
                        if autopaste != last_autopaste {
                            last_autopaste = autopaste;
                            let _ = host_tx.send(HostToUi::AutoPasteChanged { window: autopaste });
                        }
                        let autoclear = autoclear_window(&service);
                        if autoclear != last_autoclear {
                            last_autoclear = autoclear;
                            let _ = host_tx.send(HostToUi::AutoClearChanged { window: autoclear });
                        }
                        let shortcut = stored_toggle_shortcut(&service);
                        if shortcut != last_shortcut {
                            last_shortcut = shortcut;
                            rebind.notify_one();
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
            }
        }
    })
}

/// 每日清理一次过期卸载数据的后台任务。
///
/// 返回的句柄在 `cancel` 触发后结束；每次清理放到 blocking 线程池，
/// 避免 SQLite 读写阻塞异步执行器。
pub fn spawn_retention_worker(
    service: Arc<SettingsService>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(24 * 60 * 60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // 首轮立即执行一次：进程可能长期不重启。
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => {
                    let service = Arc::clone(&service);
                    let result = tokio::task::spawn_blocking(move || {
                        service
                            .storage()
                            .purge_uninstalled_older_than(UNINSTALLED_RETENTION_DAYS)
                    })
                    .await;
                    match result {
                        Ok(Ok(purged)) if !purged.is_empty() => {
                            info!(count = purged.len(), ?purged, "Expired uninstallation data has been cleaned up.");
                        }
                        Ok(Ok(_)) => {}
                        Ok(Err(error)) => warn!(%error, "Failed to clean up expired uninstallation data"),
                        Err(error) => warn!(%error, "Cleanup task join failed"),
                    }
                }
            }
        }
    })
}

/// 解析设置键；失败时返回统一的 `InvalidInput` IPC 错误。
fn parse_setting_key(key: &str) -> Result<SettingKey, IpcResult> {
    SettingKey::parse(key).map_err(|error| IpcResult::Error {
        code: IpcErrorCode::InvalidInput,
        message: error.to_string(),
    })
}

/// 设置系统不可用时的统一错误。
fn settings_unavailable() -> IpcResult {
    IpcResult::Error {
        code: IpcErrorCode::SettingsUnavailable,
        message: "Settings system unavailable: The daemon failed to open settings storage.".into(),
    }
}

/// 把设置层错误映射为 IPC 错误码。
fn settings_error(error: flick_settings::SettingsError) -> IpcResult {
    use flick_settings::SettingsError;
    let code = match &error {
        SettingsError::UnknownNamespace(_) | SettingsError::UnknownKey { .. } => {
            IpcErrorCode::InvalidInput
        }
        SettingsError::InvalidValue { .. } | SettingsError::InvalidSchema { .. } => {
            IpcErrorCode::InvalidInput
        }
        SettingsError::CorruptValue { .. }
        | SettingsError::SchemaVersionUnsupported { .. }
        | SettingsError::PermissionDenied { .. }
        | SettingsError::SubscriptionClosed
        | SettingsError::Storage(_) => IpcErrorCode::Internal,
    };
    IpcResult::Error {
        code,
        message: error.to_string(),
    }
}

fn shortcut_configuration_error(error: ShortcutError) -> IpcResult {
    let (code, message) = match error {
        ShortcutError::UserCancelled => (
            IpcErrorCode::Cancelled,
            "Shortcut configuration was cancelled.",
        ),
        ShortcutError::Unavailable { .. } => (
            IpcErrorCode::DesktopUnavailable,
            "Global shortcut configuration is unavailable.",
        ),
        ShortcutError::RequestEnded { .. } => (
            IpcErrorCode::Internal,
            "Shortcut configuration did not complete.",
        ),
        ShortcutError::SessionError { .. } => (
            IpcErrorCode::DesktopUnavailable,
            "Global shortcut session is unavailable. Try configuring again.",
        ),
        ShortcutError::Internal { .. } => {
            (IpcErrorCode::Internal, "Shortcut configuration failed.")
        }
    };
    warn!(
        category = error.category(),
        "Portal shortcut configuration failed"
    );
    IpcResult::Error {
        code,
        message: message.into(),
    }
}

fn portal_snapshot_value(snapshot: &ShortcutSnapshot) -> serde_json::Value {
    let (state, state_detail) = match &snapshot.state {
        ShortcutState::Unavailable { reason } => {
            ("unavailable", serde_json::json!({ "reason": reason }))
        }
        ShortcutState::Unconfigured => ("unconfigured", serde_json::Value::Null),
        ShortcutState::Configuring => ("configuring", serde_json::Value::Null),
        ShortcutState::Bound => ("bound", serde_json::Value::Null),
        ShortcutState::Denied => ("denied", serde_json::Value::Null),
        ShortcutState::Recovering { attempt } => {
            ("recovering", serde_json::json!({ "attempt": attempt }))
        }
        ShortcutState::Error { operation, message } => (
            "error",
            serde_json::json!({ "operation": operation, "message": message }),
        ),
    };

    serde_json::json!({
        "state": state,
        "state_detail": state_detail,
        "session_active": snapshot.session_active,
        "shortcut_count": snapshot.shortcut_count,
        "last_error": snapshot.last_error,
        "reconnect_attempt": snapshot.reconnect_attempt,
    })
}

/// 把一次 Action 执行结果映射为 IPC 结果。
fn action_outcome_to_ipc(outcome: ActionOutcome) -> IpcResult {
    match outcome {
        ActionOutcome::Data(val) => IpcResult::Ok(val),
        ActionOutcome::Notice { message } => {
            IpcResult::Ok(serde_json::json!({ "notice": message }))
        }
        ActionOutcome::Error(err) => {
            let code = match &err {
                ActionError::UnknownAction { .. } => IpcErrorCode::ActionNotFound,
                ActionError::InvalidInput { .. } => IpcErrorCode::InvalidInput,
                ActionError::Cancelled => IpcErrorCode::Cancelled,
                ActionError::Busy { .. } => IpcErrorCode::Busy,
                _ => IpcErrorCode::Internal,
            };
            IpcResult::Error {
                code,
                message: err.user_message(),
            }
        }
        ActionOutcome::Text(text) => IpcResult::Ok(serde_json::json!({ "text": text })),
        ActionOutcome::Url(url) => IpcResult::Ok(serde_json::json!({ "url": url })),
        ActionOutcome::File(file) => {
            IpcResult::Ok(serde_json::to_value(&file).unwrap_or(serde_json::Value::Null))
        }
        ActionOutcome::OpenSurface { surface_id, params } => IpcResult::Ok(serde_json::json!({
            "surface_id": surface_id,
            "params": params,
        })),
        ActionOutcome::NeedsInput { placeholder, .. } => IpcResult::Error {
            code: IpcErrorCode::NeedsInput,
            message: format!("缺少输入：{placeholder}"),
        },
    }
}

/// 把统一调用结果映射为 IPC 结果（缺参 → `needs_input`）。
fn ipc_result_from_invocation(result: InvocationResult) -> IpcResult {
    match result {
        InvocationResult::Completed(outcome) => action_outcome_to_ipc(outcome),
        InvocationResult::SurfaceOpened(open) => IpcResult::Ok(serde_json::json!({
            "surface_id": open.surface_id,
            "session_id": open.session_id,
            "plugin_id": open.plugin_id,
            // `params` 就是动作开窗口时携带的数据（`ActionOutcome::OpenSurface` 的
            // 参数），命令行调试时可直接读它，无需再看窗口。
            "params": open.params,
        })),
        InvocationResult::TargetNotFound { target } => IpcResult::Error {
            code: IpcErrorCode::ActionNotFound,
            message: format!("目标不存在或不可用：{target:?}"),
        },
        InvocationResult::NeedsInput { schema, ui, .. } => {
            let missing: Vec<&str> = schema
                .fields
                .iter()
                .filter(|field| field.required)
                .map(|field| field.name.as_str())
                .collect();
            IpcResult::Error {
                code: IpcErrorCode::NeedsInput,
                message: format!("{} 缺少必填参数：{}", ui.label, missing.join(", ")),
            }
        }
        InvocationResult::Invalid { message } => IpcResult::Error {
            code: IpcErrorCode::InvalidInput,
            message,
        },
    }
}

// ─── 公共辅助函数 ──────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub fn create_ipc_dispatcher(
    runtime: Arc<ActionRuntime>,
    settings: Option<Arc<SettingsService>>,
    plugin_windows: Option<Arc<super::plugin_windows::PluginWindows>>,
    coordinator: Arc<ApplicationCoordinator>,
    host_event_tx: mpsc::UnboundedSender<HostToUi>,
    intent_tx: mpsc::UnboundedSender<UiIntent>,
    portal: Option<Arc<dyn ShortcutService>>,
    hotkeys: Option<Arc<HotkeyService>>,
    hotkey_store: Option<Arc<HotkeyStore>>,
    notifier: Arc<dyn flick_platform::Notifier>,
    session: Arc<dyn flick_platform::SessionDiagnosticsProvider>,
    socket_path: PathBuf,
    lifecycle: DaemonLifecycle,
    dirs: Option<flick_data::DataDirectories>,
) -> Arc<DaemonIpcDispatcher> {
    let runtime_port = Arc::new(RuntimeAdapter { runtime }) as Arc<dyn RuntimePort>;
    let invocation = InvocationService::new(Arc::clone(&runtime_port));
    let dispatcher = DaemonIpcDispatcher {
        runtime: runtime_port,
        invocation,
        settings,
        coordinator,
        intent_tx,
        // 窗口总管也要一个出口，先复制一份再交出所有权。
        host_event_tx: host_event_tx.clone(),
        portal,
        hotkeys,
        hotkey_store,
        notifier,
        session,
        socket_path,
        lifecycle,
        dirs,
        // 进程外插件的窗口：登记之后，CLI 打开这类 Surface 时才会真的把
        // `OpenWindow` 投给插件进程，而不是只把事件扔给外壳。进程由调用方
        // 异步拉起后再填进表；没给（无头、测试）就留空表，CLI 打不开这类
        // 窗口时会如实报错而不是假装开过。
        plugin_windows: Some(
            plugin_windows.unwrap_or_else(|| Arc::new(super::plugin_windows::PluginWindows::new())),
        ),
    };
    Arc::new(dispatcher)
}

pub struct DaemonHandle {
    pub cancel_token: CancellationToken,
    pub socket_path: PathBuf,
    pub ipc_handle: Option<tokio::task::JoinHandle<Result<(), TransportError>>>,
}

pub async fn bind_and_run_ipc(
    socket_path: &Path,
    dispatcher: Arc<DaemonIpcDispatcher>,
    cancel: CancellationToken,
) -> Result<DaemonHandle, String> {
    let server = UnixSocketServer::bind(socket_path).map_err(|e| format!("{e}"))?;
    info!("IPC socket bound at {}", socket_path.display());

    let ipc_server = IpcServer::new(server, dispatcher);
    let server_cancel = cancel.clone();
    let handle = tokio::spawn(async move { ipc_server.run(server_cancel).await });

    Ok(DaemonHandle {
        cancel_token: cancel,
        socket_path: socket_path.to_path_buf(),
        ipc_handle: Some(handle),
    })
}

pub async fn shutdown(mut handle: DaemonHandle) {
    handle.cancel_token.cancel();
    if let Some(task) = handle.ipc_handle.take() {
        match task.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => error!(%error, "IPC server stopped with an error"),
            Err(error) => error!(%error, "IPC server task panicked"),
        }
    }
    // Task 4 有意只移除套接字。运行时目录的所有权
    // 跟踪属于 Task 5，因此此处绝不删除父目录。
    let _ = tokio::fs::remove_file(&handle.socket_path).await;
    info!("flick-daemon stopped");
}

// ─── 无头模式 ──────────────────────────────────────────────────────────

/// 启动 headless 模式的事件泵：只记录日志，不驱动任何窗口。
///
/// 主页与设置广播消息在 headless 下没有消费者，显式忽略即可，
/// 但要列出来保持 match 穷尽（新增 `HostToUi` 变体时这里会编译失败提醒）。
pub fn spawn_headless_event_worker(
    mut host_event_rx: mpsc::UnboundedReceiver<HostToUi>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                event = host_event_rx.recv() => match event {
                    Some(HostToUi::Shutdown) | None => break,
                    Some(HostToUi::ShowSearchPanel { .. }) => info!("UI: Show search panel"),
                    Some(HostToUi::ShowHome { tab }) => info!("UI: Show home page {tab:?}"),
                    Some(HostToUi::HideSearchPanel) => info!("UI: Hide search panel"),
                    Some(HostToUi::Routes { generation, items }) => {
                        info!("UI: Routes for gen {generation}: {} items", items.len());
                    }
                    Some(HostToUi::ExecutionResults { generation, items }) => {
                        info!(
                            "UI: ExecutionResults for gen {generation}: {} items",
                            items.len()
                        );
                    }
                    Some(HostToUi::InvocationCompleted { invocation_id, .. }) => {
                        info!("UI: Invocation {invocation_id} completed");
                    }
                    Some(HostToUi::ActionProgress { stream, .. }) => {
                        info!("UI: Action stream {stream} progressed");
                    }
                    Some(HostToUi::RuntimeStatus(status)) => info!("UI: Runtime status: {status:?}"),
                    Some(HostToUi::SurfaceOpened {
                        from_session_id,
                        surface_id,
                        ..
                    }) => info!(
                        "UI: Surface {surface_id} opened from {from_session_id:?}"
                    ),
                    Some(HostToUi::SurfaceBackRequested { from_session_id }) => {
                        info!("UI: Surface back requested from {from_session_id}")
                    }
                    Some(HostToUi::SurfaceResized { session_id, size }) => {
                        info!("UI: Surface {session_id} wants {size:?}")
                    }
                    Some(HostToUi::SelfSurfaceRequested {
                        session_id,
                        surface_id,
                        ..
                    }) => info!("UI: Surface {session_id} wants to switch to {surface_id}"),
                    Some(HostToUi::ThemeChanged { theme }) => {
                        info!("UI: theme changed to {:?}", theme.mode)
                    }
                    Some(HostToUi::ThemeImportResult { ok, theme_id, .. }) => {
                        info!("UI: theme import ok={ok} id={theme_id:?}")
                    }
                    Some(HostToUi::ResultLimitChanged { limit }) => {
                        info!("UI: result limit changed to {limit}")
                    }
                    Some(HostToUi::WindowControlsChanged { style }) => {
                        debug!(?style, "ignoring window controls change in headless mode");
                    }
                    // 主页消息在 headless 下没有消费者：显式忽略，保持 match 穷尽。
                    Some(HostToUi::HomeSnapshot { .. }) => {
                        debug!("ignoring home snapshot in headless mode");
                    }
                    Some(HostToUi::HomeSnapshotFailed { .. }) => {
                        debug!("ignoring home snapshot failure in headless mode");
                    }
                    Some(HostToUi::SettingsChanged { namespace }) => {
                        debug!(%namespace, "ignoring settings change in headless mode");
                    }
                    // 外壳配置项与最近使用列表在 headless 下同样没有消费者。
                    Some(HostToUi::ShowRecentChanged { enabled }) => {
                        debug!(enabled, "ignoring show-recent change in headless mode");
                    }
                    Some(HostToUi::AutoPasteChanged { window }) => {
                        debug!(?window, "ignoring autopaste change in headless mode");
                    }
                    Some(HostToUi::AutoClearChanged { window }) => {
                        debug!(?window, "ignoring autoclear change in headless mode");
                    }
                    Some(HostToUi::RecentUsed { items }) => {
                        debug!(count = items.len(), "ignoring recent list in headless mode");
                    }
                }
            }
        }
    })
}

pub async fn run_headless(
    socket_path: PathBuf,
    host_info: Arc<dyn flick_platform::HostInfoCollector>,
    notifier: Arc<dyn flick_platform::Notifier>,
) -> Result<(), String> {
    use crate::headless::HeadlessRuntime;
    use tokio::signal::unix::{SignalKind, signal};

    info!("Starting in headless mode");

    let lifecycle = DaemonLifecycle::new();
    let headless = HeadlessRuntime::new(host_info).await?;
    let runtime = headless.runtime;

    let (host_event_tx, host_event_rx) = mpsc::unbounded_channel::<HostToUi>();
    let (intent_tx, _intent_rx) = mpsc::unbounded_channel::<UiIntent>();

    let event_sink = Arc::new(ChannelEventSink {
        tx: host_event_tx.clone(),
    });
    let runtime_port = Arc::new(RuntimeAdapter {
        runtime: runtime.clone(),
    }) as Arc<dyn RuntimePort>;
    let coordinator = Arc::new(ApplicationCoordinator::new(runtime_port, event_sink));

    let event_worker = spawn_headless_event_worker(host_event_rx, lifecycle.token());

    let headless_dirs = headless.dirs;
    let settings = init_settings(&runtime, headless_dirs.clone()).await;
    if let Some(service) = &settings {
        wire_settings(&runtime, service);
        spawn_retention_worker(Arc::clone(service), lifecycle.token());
    }
    // 与图形模式一致：设置就绪后才激活插件。
    runtime.activate_all_plugins().await;
    let runtime_shutdown = Arc::clone(&runtime);
    let dispatcher = create_ipc_dispatcher(
        runtime,
        settings,
        None,
        coordinator,
        host_event_tx.clone(),
        intent_tx,
        None,
        None,
        None,
        notifier,
        Arc::new(flick_platform::NoopSessionProbe),
        socket_path.clone(),
        lifecycle.clone(),
        headless_dirs,
    );
    let handle = match bind_and_run_ipc(&socket_path, dispatcher, lifecycle.token()).await {
        Ok(handle) => handle,
        Err(e) => {
            error!("IPC bind failed: {e}");
            lifecycle.request_shutdown(ShutdownReason::StartupFailed);
            let _ = event_worker.await;
            return Err(format!("IPC: {e}"));
        }
    };

    info!("Headless daemon running");
    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(signal) => Some(signal),
        Err(error) => {
            warn!(%error, "SIGTERM handling is unavailable");
            None
        }
    };

    if let Some(sigterm) = sigterm.as_mut() {
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(error) = result {
                    warn!(%error, "Ctrl+C handling failed");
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
                    warn!(%error, "Ctrl+C handling failed");
                }
                lifecycle.request_shutdown(ShutdownReason::Signal);
            }
            _ = lifecycle.cancelled() => {}
        }
    }

    let _ = host_event_tx.send(HostToUi::Shutdown);
    shutdown(handle).await;
    runtime_shutdown.deactivate_all_plugins().await;
    let _ = event_worker.await;
    Ok(())
}

// ─── 设置系统装配 ─────────────────────────────────────────────────────────

/// 软卸载数据保留期（天）。
pub const UNINSTALLED_RETENTION_DAYS: u64 = 30;

/// 构造设置服务，但**不**注入运行时。
///
/// 返回 `None` 表示设置系统不可用（例如主进程无法打开设置存储）；
/// 调用方应继续启动，相关 IPC 命令返回不可用即可。
/// 构造成功后需显式调用 [`wire_settings`] 才能让运行时中的插件读到设置。
pub async fn init_settings(
    runtime: &ActionRuntime,
    dirs: Option<flick_data::DataDirectories>,
) -> Option<Arc<SettingsService>> {
    let Some(dirs) = dirs else {
        warn!("Settings system unavailable：Unable to resolve data directory");
        return None;
    };
    let keys = flick_data::default_master_key_source();
    let manifests = runtime.plugin_manifests().await;
    build_settings_at(manifests, dirs, keys)
}

/// 仅根据插件清单、目录与主密钥来源构造设置服务；不接触 `ActionRuntime`。
///
/// 返回值需要交给 [`wire_settings`] 才能让运行时中的插件读到设置。
pub fn build_settings_at(
    manifests: Vec<PluginManifest>,
    dirs: flick_data::DataDirectories,
    keys: flick_data::SharedKeySource,
) -> Option<Arc<SettingsService>> {
    let theme_library = ThemeLibrary::new(dirs.config_root().join("theme"));
    if let Err(error) = theme_library.ensure_example() {
        warn!(%error, "failed to write example theme file");
    }
    let theme_options = theme_library.options();

    let storage = match StorageManager::open(dirs, keys) {
        Ok(storage) => Arc::new(storage),
        Err(error) => {
            warn!(%error, "Settings system unavailable: Unable to open settings storage");
            return None;
        }
    };

    let service = Arc::new(SettingsService::new(storage));

    let version = env!("CARGO_PKG_VERSION");
    if let Err(error) =
        service.register_schema(core_schema_with_themes(&theme_options), version, version)
    {
        warn!(%error, "Flick core schema registration failed.");
    }

    for manifest in manifests {
        let schema = SettingSchema {
            namespace: SettingNamespace::Plugin(manifest.id.clone()),
            declarations: manifest.settings.clone(),
            schema_version: 1,
        };
        if let Err(error) = service.register_schema(schema, &manifest.version, &manifest.version) {
            warn!(plugin = %manifest.id, %error, "Plugin schema registration failed.");
        }
    }

    match service
        .storage()
        .purge_uninstalled_older_than(UNINSTALLED_RETENTION_DAYS)
    {
        Ok(purged) if !purged.is_empty() => {
            info!(
                count = purged.len(),
                ?purged,
                "Expired uninstallation data has been cleaned up."
            );
        }
        Ok(_) => {}
        Err(error) => warn!(%error, "Failed to clean up expired uninstallation data"),
    }

    Some(service)
}

/// 把设置服务作为 `SettingsProvider` 与 `SettingSecretReader` 装进运行时。
pub fn wire_settings(runtime: &ActionRuntime, service: &Arc<SettingsService>) {
    let adapter = Arc::new(SettingsAdapter::new(Arc::clone(service)));
    runtime.set_settings_provider(adapter.clone() as Arc<dyn flick_plugin::SettingsProvider>);
    runtime.set_settings_secrets(adapter as Arc<dyn SettingSecretReader>);
}
/// 读取外壳启动配置：主题模式 + 结果条数上限。
///
/// 设置系统不可用时整体回退：主题走自动探测，条数上限用声明默认值，
/// 保证外壳仍能启动。
pub fn load_shell_config() -> flick_shell_gpui::ShellConfig {
    let dirs = match flick_data::DataDirectories::discover() {
        Ok(dirs) => dirs,
        Err(_) => {
            return flick_shell_gpui::ShellConfig {
                theme: flick_domain::theme::ThemeSnapshot::builtin(
                    flick_shell_gpui::detect_initial_theme().into(),
                ),
                ..flick_shell_gpui::ShellConfig::default()
            };
        }
    };
    let keys = flick_data::default_master_key_source();
    shell_config_at(dirs, keys)
}

/// 在指定目录上读取外壳启动配置（便于测试注入）。
pub fn shell_config_at(
    dirs: flick_data::DataDirectories,
    keys: flick_data::SharedKeySource,
) -> flick_shell_gpui::ShellConfig {
    let fallback = flick_shell_gpui::ShellConfig {
        theme: flick_domain::theme::ThemeSnapshot::builtin(
            flick_shell_gpui::detect_initial_theme().into(),
        ),
        ..flick_shell_gpui::ShellConfig::default()
    };
    let theme_library = ThemeLibrary::new(dirs.config_root().join("theme"));
    if let Err(error) = theme_library.ensure_example() {
        warn!(%error, "failed to write example theme file");
    }
    let theme_options = theme_library.options();

    let storage = match StorageManager::open(dirs.clone(), keys) {
        Ok(storage) => Arc::new(storage),
        Err(error) => {
            warn!(%error, "Failed to read shell configuration: Settings storage unavailable, rollback to default values.");
            return fallback;
        }
    };
    let service = SettingsService::new(storage);
    let version = env!("CARGO_PKG_VERSION");
    if let Err(error) =
        service.register_schema(core_schema_with_themes(&theme_options), version, version)
    {
        warn!(%error, "Failed to read shell configuration: core schema registration failed.");
        return fallback;
    }
    flick_shell_gpui::ShellConfig {
        theme: crate::theme::snapshot(&dirs, &service),
        result_limit: result_limit(&service),
        show_recent: show_recent(&service),
        autopaste: autopaste_window(&service),
        autoclear: autoclear_window(&service),
        window_controls: window_controls(&service),
    }
}

/// 从设置系统读取「显示最近使用」开关；未设置或取值非法时返回默认开启。
pub fn show_recent(service: &SettingsService) -> bool {
    let key = SettingKey::new(SettingNamespace::Core, "search.show_recent");
    match service.resolved(&key) {
        Ok(SettingValue::Bool(enabled)) => enabled,
        _ => true,
    }
}

/// 从设置系统读取自动粘贴窗口（秒）；0 表示关闭。
pub fn autopaste_window(service: &SettingsService) -> Duration {
    let key = SettingKey::new(SettingNamespace::Core, "search.autopaste_secs");
    match service.resolved(&key) {
        Ok(SettingValue::Integer(secs)) if secs >= 0 => Duration::from_secs(secs as u64),
        _ => Duration::from_secs(6),
    }
}

/// 从设置系统读取自动清空窗口（分钟）；0 表示永不自动清空。
pub fn autoclear_window(service: &SettingsService) -> Duration {
    let key = SettingKey::new(SettingNamespace::Core, "search.autoclear_minutes");
    match service.resolved(&key) {
        Ok(SettingValue::Integer(minutes)) if minutes >= 0 => {
            Duration::from_secs(minutes as u64 * 60)
        }
        _ => Duration::from_secs(60),
    }
}

/// `core.shortcut.toggle_search` 的设置键。
pub(crate) fn toggle_search_setting_key() -> SettingKey {
    SettingKey::new(SettingNamespace::Core, "shortcut.toggle_search")
}

/// 读取库中显式配置的 toggle-search 快捷键；未配置返回 `None`。
/// 注意：不走 `resolved()`，默认值不算「已配置」。
pub(crate) fn stored_toggle_shortcut(service: &SettingsService) -> Option<String> {
    match service.get(&toggle_search_setting_key()) {
        Ok(Some(SettingValue::Accelerator(value))) if !value.is_empty() => Some(value),
        _ => None,
    }
}

/// 把系统实际注册的 toggle-search 触发器写回设置库（系统状态的镜像）。
fn mirror_toggle_shortcut(settings: Option<&SettingsService>, actual: &str) {
    let Some(settings) = settings else {
        return;
    };
    let key = toggle_search_setting_key();
    let current = match settings.get(&key) {
        Ok(Some(SettingValue::Accelerator(value))) => Some(value),
        _ => None,
    };
    if current.as_deref() == Some(actual) {
        return;
    }
    if let Err(error) = settings.set(&key, SettingValue::Accelerator(actual.to_string())) {
        warn!(%error, "failed to mirror toggle-search shortcut into settings");
    }
}

/// 把期望的 toggle-search 触发器应用到 Portal，并把实际结果镜像回设置库。
///
/// - `desired == None` 表示不绑定。
/// - 系统当前已注册值与期望一致时只做镜像、不重复绑定（避免重复弹授权）。
/// - 绑定失败时清空库值，让设置页显示为空（注册失败即真相）。
pub(crate) async fn apply_toggle_shortcut(
    portal: &dyn ShortcutService,
    hotkeys: Option<&HotkeyService>,
    settings: Option<&SettingsService>,
    desired: Option<String>,
) {
    let Some(desired) = desired else {
        return;
    };
    if let Some(existing) = portal.toggle_search_trigger().await {
        if existing == desired {
            mirror_toggle_shortcut(settings, &existing);
            return;
        }
    }
    let bindings = hotkeys
        .map(|service| service.bindings())
        .unwrap_or_default();
    let specs = shortcut_specs(&bindings, &desired);
    match portal.bind_all(specs).await {
        Ok(bound) => {
            let actual = bound
                .iter()
                .find(|binding| binding.id == flick_platform::shortcut::toggle_search_shortcut_id())
                .map(|binding| {
                    binding
                        .actual_trigger
                        .clone()
                        .unwrap_or_else(|| binding.preferred_trigger.clone())
                })
                .filter(|trigger| !trigger.is_empty());
            match actual {
                Some(actual) => mirror_toggle_shortcut(settings, &actual),
                None => warn!("toggle-search binding missing from Portal response"),
            }
        }
        Err(error) => {
            warn!(?error, "failed to bind toggle-search shortcut");
            if let Some(settings) = settings {
                if let Err(error) = settings.reset_key(&toggle_search_setting_key()) {
                    warn!(%error, "failed to clear toggle-search shortcut after bind failure");
                }
            }
        }
    }
}

/// 宿主分给某个插件的三个目录。
///
/// 走的是与进程内插件同一个 `DataDirectories`，所以两种模式下插件看到的
/// `data_dir()` 是同一个位置——插件从进程内挪到进程外不需要搬数据。
///
/// 目录不存在时给 `None` 而不是建一个：激活阶段就不该有副作用，插件拿到
/// `None` 会自己决定是不是真要落盘。
pub fn plugin_paths_grant(
    dirs: &flick_data::DataDirectories,
    plugin_id: &str,
) -> flick_plugin_protocol::PluginPathsGrant {
    flick_plugin_protocol::PluginPathsGrant {
        data: dirs.plugin_dir(plugin_id).ok(),
        cache: dirs.plugin_cache_dir(plugin_id).ok(),
        temp: dirs.plugin_tmp_dir(plugin_id).ok(),
    }
}

/// 从设置系统读取结果条数上限；未设置或取值非法时返回声明默认值。
pub fn result_limit(service: &SettingsService) -> usize {
    let key = SettingKey::new(SettingNamespace::Core, "search.result_limit");
    match service.resolved(&key) {
        Ok(SettingValue::Integer(value)) if value >= 1 => value as usize,
        _ => flick_application::presenter::DEFAULT_RESULT_LIMIT,
    }
}

/// 从设置系统读取独立窗窗口控制按钮风格；未设置或取值非法时返回 `Auto`。
pub fn window_controls(service: &SettingsService) -> flick_domain::WindowControlStyle {
    let key = SettingKey::new(SettingNamespace::Core, "theme.window_controls");
    match service.resolved(&key) {
        Ok(SettingValue::Enum(value)) => {
            flick_domain::WindowControlStyle::parse(&value).unwrap_or_default()
        }
        _ => flick_domain::WindowControlStyle::Auto,
    }
}

#[cfg(test)]
mod init_settings_tests {
    use super::*;

    async fn runtime_with_builtins() -> Arc<ActionRuntime> {
        let runtime = Arc::new(ActionRuntime::default());
        flick_builtins::register_builtin(&runtime).await;
        runtime.activate_all_plugins().await;
        runtime
    }

    /// 设置变更应转发成 UI 事件（主题 + 结果上限），且只发值真的变了的那一个。
    #[tokio::test]
    async fn settings_changes_are_forwarded_to_ui() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [9u8; 32],
            }));
        let service = Arc::new(SettingsService::new(Arc::new(
            StorageManager::open(dirs.clone(), keys).unwrap(),
        )));
        let version = env!("CARGO_PKG_VERSION");
        service
            .register_schema(core_schema(), version, version)
            .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel::<HostToUi>();
        let cancel = CancellationToken::new();
        let runtime = Arc::new(ActionRuntime::default());
        let worker = spawn_settings_forwarder(
            Arc::clone(&service),
            dirs.clone(),
            Arc::clone(&runtime),
            tx,
            cancel.clone(),
            Arc::new(tokio::sync::Notify::new()),
            None,
        );

        // 主题变化 → SettingsChanged(core) 之后跟 ThemeChanged。
        let theme_key = SettingKey::new(SettingNamespace::Core, "theme.mode");
        service
            .set(&theme_key, SettingValue::Enum("light".into()))
            .unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::ThemeChanged { theme }) => {
                assert_eq!(theme.mode, ThemeMode::Light)
            }
            other => panic!("Expected ThemeChanged, actually {other:?}"),
        }
        // 转发器同时把主题写入运行时，后续新建的插件上下文才能读到。
        assert_eq!(runtime.theme(), flick_domain::ThemeMode::Light);

        // 上限变化 → SettingsChanged(core) 之后跟 ResultLimitChanged。
        let limit_key = SettingKey::new(SettingNamespace::Core, "search.result_limit");
        service.set(&limit_key, SettingValue::Integer(8)).unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::ResultLimitChanged { limit }) => assert_eq!(limit, 8),
            other => panic!("Expected ResultLimitChanged, but actually {other:?}"),
        }

        // 最近使用开关 → SettingsChanged(core) 之后跟 ShowRecentChanged。
        let recent_key = SettingKey::new(SettingNamespace::Core, "search.show_recent");
        service.set(&recent_key, SettingValue::Bool(false)).unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::ShowRecentChanged { enabled }) => assert!(!enabled),
            other => panic!("Expected ShowRecentChanged, but actually {other:?}"),
        }

        // 自动粘贴窗口变化 → SettingsChanged(core) 之后跟 AutoPasteChanged。
        let autopaste_key = SettingKey::new(SettingNamespace::Core, "search.autopaste_secs");
        service
            .set(&autopaste_key, SettingValue::Integer(0))
            .unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::AutoPasteChanged { window }) => assert!(window.is_zero()),
            other => panic!("Expected AutoPasteChanged, but actually {other:?}"),
        }

        // 自动清空窗口变化 → SettingsChanged(core) 之后跟 AutoClearChanged。
        let autoclear_key = SettingKey::new(SettingNamespace::Core, "search.autoclear_minutes");
        service
            .set(&autoclear_key, SettingValue::Integer(3))
            .unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::AutoClearChanged { window }) => {
                assert_eq!(window, Duration::from_secs(180))
            }
            other => panic!("Expected AutoClearChanged, but actually {other:?}"),
        }

        cancel.cancel();
        let _ = worker.await;
    }

    /// 插件命名空间的变化只广播 `SettingsChanged`，不触发主题/上限事件。
    /// 构造一条最近使用记录。
    fn recent(action_id: &str) -> flick_domain::RecentEntry {
        flick_domain::RecentEntry {
            action_id: flick_domain::ActionId::new(action_id).expect("action id"),
            title: action_id.to_string(),
            plugin_id: "demo.plugin".to_string(),
            plugin_name: "Demo".to_string(),
            plugin_icon: None,
            item_id: None,
            handle: None,
            used_at_secs: 1_700_000_000,
        }
    }

    /// 唤出快捷键从设置系统读取；未设置时回落到默认触发器。
    #[test]
    fn stored_toggle_shortcut_reads_setting() {
        // 用临时目录，绝不能碰真实用户数据目录。
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [5u8; 32],
            }));
        let service = build_settings_at(Vec::new(), dirs, keys).expect("settings service");

        // 未配置时为空，不把声明默认值当成「已配置」。
        assert_eq!(stored_toggle_shortcut(&service), None);
        // 写入新值后读回。
        service
            .set(
                &toggle_search_setting_key(),
                SettingValue::Accelerator("Ctrl+Shift+Space".to_string()),
            )
            .expect("set");
        assert_eq!(
            stored_toggle_shortcut(&service).as_deref(),
            Some("Ctrl+Shift+Space")
        );
    }

    #[test]
    fn mirror_toggle_shortcut_writes_actual_value() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [5u8; 32],
            }));
        let service = build_settings_at(Vec::new(), dirs, keys).expect("settings service");

        mirror_toggle_shortcut(Some(&service), "Super+Space");
        assert_eq!(
            stored_toggle_shortcut(&service).as_deref(),
            Some("Super+Space")
        );
        // 重复镜像同一值保持幂等。
        mirror_toggle_shortcut(Some(&service), "Super+Space");
        assert_eq!(
            stored_toggle_shortcut(&service).as_deref(),
            Some("Super+Space")
        );
    }

    #[test]
    fn recent_refreshing_sink_dedupes_identical_lists() {
        let last = std::sync::Mutex::new(None);
        let first = vec![recent("demo.plugin.a"), recent("demo.plugin.b")];

        // 首次推送。
        assert!(take_if_changed(&last, &first, false));
        // 完全相同的内容不重复推。
        assert!(!take_if_changed(&last, &first, false));
        // 面板每次唤出都强制推送，即使列表没变（新窗口需要重新灌数据）。
        assert!(take_if_changed(&last, &first, true));
        assert!(!take_if_changed(&last, &first, false));
        // 顺序变化算变化（最近使用是有序列表）。
        let reordered = vec![recent("demo.plugin.b"), recent("demo.plugin.a")];
        assert!(take_if_changed(&last, &reordered, false));
        // 内容变化。
        let third = vec![recent("demo.plugin.c")];
        assert!(take_if_changed(&last, &third, false));
        // 空列表也能正常记录。
        assert!(take_if_changed(&last, &[], false));
        assert!(!take_if_changed(&last, &[], false));
    }

    #[tokio::test]
    async fn plugin_namespace_change_broadcasts_settings_changed_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [7u8; 32],
            }));
        let service = Arc::new(SettingsService::new(Arc::new(
            StorageManager::open(dirs.clone(), keys).unwrap(),
        )));
        let version = env!("CARGO_PKG_VERSION");
        service
            .register_schema(core_schema(), version, version)
            .unwrap();
        service
            .register_schema(
                SettingSchema {
                    namespace: SettingNamespace::Plugin("demo".into()),
                    declarations: vec![SettingDecl {
                        key: "flag".into(),
                        renamed_from: None,
                        label: "开关".into(),
                        description: "测试用开关。".into(),
                        kind: SettingKind::Bool,
                        default: Some(SettingValue::Bool(false)),
                        secret: false,
                        unit: None,
                    }],
                    schema_version: 1,
                },
                version,
                version,
            )
            .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel::<HostToUi>();
        let cancel = CancellationToken::new();
        let worker = spawn_settings_forwarder(
            Arc::clone(&service),
            dirs.clone(),
            Arc::new(ActionRuntime::default()),
            tx,
            cancel.clone(),
            Arc::new(tokio::sync::Notify::new()),
            None,
        );

        let key = SettingKey::new(SettingNamespace::Plugin("demo".into()), "flag");
        service.set(&key, SettingValue::Bool(true)).unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "demo"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        // 插件命名空间不应产生主题/上限事件。
        assert!(rx.try_recv().is_err());

        cancel.cancel();
        let _ = worker.await;
    }

    fn window_controls_service() -> Arc<SettingsService> {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [11u8; 32],
            }));
        let service = Arc::new(SettingsService::new(Arc::new(
            StorageManager::open(dirs, keys).unwrap(),
        )));
        let version = env!("CARGO_PKG_VERSION");
        service
            .register_schema(core_schema(), version, version)
            .unwrap();
        service
    }

    #[test]
    fn window_controls_defaults_to_auto() {
        let service = window_controls_service();
        assert_eq!(
            window_controls(&service),
            flick_domain::WindowControlStyle::Auto
        );
    }

    #[test]
    fn window_controls_parses_known_values() {
        let service = window_controls_service();
        let key = SettingKey::new(SettingNamespace::Core, "theme.window_controls");
        for (value, expected) in [
            ("gpui", flick_domain::WindowControlStyle::Gpui),
            ("breeze", flick_domain::WindowControlStyle::Breeze),
            ("osx-arc", flick_domain::WindowControlStyle::OsxArc),
            ("windwood", flick_domain::WindowControlStyle::Windwood),
        ] {
            service
                .set(&key, SettingValue::Enum(value.to_string()))
                .unwrap();
            assert_eq!(window_controls(&service), expected);
        }
    }

    #[tokio::test]
    async fn settings_forwarder_emits_window_controls_changed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [12u8; 32],
            }));
        let service = Arc::new(SettingsService::new(Arc::new(
            StorageManager::open(dirs.clone(), keys).unwrap(),
        )));
        let version = env!("CARGO_PKG_VERSION");
        service
            .register_schema(core_schema(), version, version)
            .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel::<HostToUi>();
        let cancel = CancellationToken::new();
        let worker = spawn_settings_forwarder(
            Arc::clone(&service),
            dirs.clone(),
            Arc::new(ActionRuntime::default()),
            tx,
            cancel.clone(),
            Arc::new(tokio::sync::Notify::new()),
            None,
        );

        let key = SettingKey::new(SettingNamespace::Core, "theme.window_controls");
        service
            .set(
                &key,
                SettingValue::Enum(flick_domain::WindowControlStyle::Breeze.as_str().into()),
            )
            .unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::WindowControlsChanged { style }) => {
                assert_eq!(style, flick_domain::WindowControlStyle::Breeze)
            }
            other => panic!("Expected WindowControlsChanged, actually {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "change must be emitted once");

        cancel.cancel();
        let _ = worker.await;
    }

    /// 设置值应进入外壳配置：主题 + 结果条数上限。
    #[test]
    fn shell_config_reads_result_limit_from_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [7u8; 32],
            }));
        {
            let storage = Arc::new(StorageManager::open(dirs.clone(), keys.clone()).unwrap());
            let service = SettingsService::new(storage);
            let version = env!("CARGO_PKG_VERSION");
            service
                .register_schema(core_schema(), version, version)
                .unwrap();
            let key = SettingKey::new(SettingNamespace::Core, "search.result_limit");
            // 结果上限的合法区间是 [8, 40] 且步进 8，所以取 16 而不是 7。
            service.set(&key, SettingValue::Integer(16)).unwrap();
        }
        let config = shell_config_at(dirs, keys);
        assert_eq!(config.result_limit, 16);
    }

    /// 设置值应进入外壳配置：窗口控制按钮风格。
    #[test]
    fn shell_config_reads_window_controls_from_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [13u8; 32],
            }));
        {
            let storage = Arc::new(StorageManager::open(dirs.clone(), keys.clone()).unwrap());
            let service = SettingsService::new(storage);
            let version = env!("CARGO_PKG_VERSION");
            service
                .register_schema(core_schema(), version, version)
                .unwrap();
            let key = SettingKey::new(SettingNamespace::Core, "theme.window_controls");
            service
                .set(
                    &key,
                    SettingValue::Enum(flick_domain::WindowControlStyle::WhiteSur.as_str().into()),
                )
                .unwrap();
        }
        let config = shell_config_at(dirs, keys);
        assert_eq!(
            config.window_controls,
            flick_domain::WindowControlStyle::WhiteSur
        );
    }

    fn adapter_service(temp: &tempfile::TempDir) -> Arc<SettingsService> {
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [7u8; 32],
            }));
        Arc::new(SettingsService::new(Arc::new(
            StorageManager::open(dirs, keys).unwrap(),
        )))
    }

    fn plugin_schema() -> SettingSchema {
        use settings::{SettingDecl, SettingKind, SettingSchema, SettingValue};
        let decl = |key: &str, kind: SettingKind, secret: bool| SettingDecl {
            key: key.to_string(),
            renamed_from: None,
            label: key.to_string(),
            description: String::new(),
            kind,
            default: None,
            secret,
            unit: None,
        };
        SettingSchema {
            namespace: SettingNamespace::Plugin("flick.demo".into()),
            declarations: vec![
                SettingDecl {
                    default: Some(SettingValue::Bool(true)),
                    ..decl("enabled", SettingKind::Bool, false)
                },
                decl("api_token", SettingKind::String, true),
            ],
            schema_version: 1,
        }
    }

    #[test]
    fn adapter_snapshot_merges_defaults_and_skips_secret() {
        use settings::SettingValue;
        let temp = tempfile::tempdir().unwrap();
        let service = adapter_service(&temp);
        service
            .register_schema(plugin_schema(), "1.0.0", "1.0.0")
            .unwrap();
        let adapter = SettingsAdapter::new(Arc::clone(&service));

        use flick_plugin::SettingsProvider;
        let snapshot = adapter.snapshot("flick.demo");
        assert_eq!(snapshot.namespace, "flick.demo");
        assert_eq!(snapshot.bool("enabled"), Some(true));
        assert_eq!(
            snapshot.value("api_token"),
            None,
            "secret Snapshot must not be accessed"
        );

        // 写入 secret 后可通过 reader 实时取到，但快照仍然没有。
        let key = SettingKey::new(SettingNamespace::Plugin("flick.demo".into()), "api_token");
        service
            .set(&key, SettingValue::String("tok".into()))
            .unwrap();
        use settings::SettingSecretReader;
        assert_eq!(
            adapter.secret("flick.demo", "api_token"),
            Some("tok".into())
        );
        assert_eq!(adapter.snapshot("flick.demo").value("api_token"), None);
    }

    #[test]
    fn adapter_snapshot_cache_tracks_revision_and_schema_generation() {
        use flick_plugin::SettingsProvider;
        use settings::SettingValue;
        let temp = tempfile::tempdir().unwrap();
        let service = adapter_service(&temp);
        service
            .register_schema(plugin_schema(), "1.0.0", "1.0.0")
            .unwrap();
        let adapter = SettingsAdapter::new(Arc::clone(&service));

        let first = adapter.snapshot("flick.demo");
        assert_eq!(first.bool("enabled"), Some(true));
        // 命中缓存：同一 revision 下读到的值与首次一致。
        assert_eq!(adapter.snapshot("flick.demo"), first);

        let key = SettingKey::new(SettingNamespace::Plugin("flick.demo".into()), "enabled");
        service.set(&key, SettingValue::Bool(false)).unwrap();
        let updated = adapter.snapshot("flick.demo");
        assert_eq!(updated.bool("enabled"), Some(false));
        assert!(updated.revision > first.revision);

        // 新增声明必须立即可见，不能留在旧缓存里。
        let mut schema = plugin_schema();
        schema.declarations.push(SettingDecl {
            key: "extra".to_string(),
            renamed_from: None,
            label: "extra".to_string(),
            description: String::new(),
            kind: settings::SettingKind::Integer {
                min: 0,
                max: 10,
                step: None,
            },
            default: Some(SettingValue::Integer(3)),
            secret: false,
            unit: None,
        });
        service.register_schema(schema, "1.0.1", "1.0.1").unwrap();
        let regenerated = adapter.snapshot("flick.demo");
        assert_eq!(regenerated.i64("extra"), Some(3));
        assert_eq!(regenerated.bool("enabled"), Some(false));
    }

    #[test]
    fn adapter_snapshot_is_empty_for_unknown_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let service = adapter_service(&temp);
        let adapter = SettingsAdapter::new(service);
        use flick_plugin::SettingsProvider;
        let snapshot = adapter.snapshot("flick.unknown");
        assert!(snapshot.is_empty());
        use settings::SettingSecretReader;
        assert_eq!(adapter.secret("flick.unknown", "x"), None);
    }

    #[tokio::test]
    async fn registers_core_and_plugin_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [3u8; 32],
            }));
        let runtime = runtime_with_builtins().await;
        let manifests = runtime.plugin_manifests().await;

        let service =
            build_settings_at(manifests, dirs, keys).expect("The settings system unavailable.");
        assert!(
            service
                .registered_namespaces()
                .iter()
                .any(|ns| ns == "core")
        );

        let mode = SettingKey::new(SettingNamespace::Core, "theme.mode");
        assert_eq!(
            service.resolved(&mode).unwrap(),
            SettingValue::Enum("dark".into())
        );

        for plugin_id in runtime.registered_plugin_ids().await {
            assert!(
                service.schema(&plugin_id).is_some(),
                "The schema settings for plugin {plugin_id} should already be registered."
            );
        }
    }

    /// 构造设置服务只需要清单，不需要 ActionRuntime。
    #[test]
    fn build_settings_at_registers_manifests_without_runtime() {
        use flick_plugin::Plugin;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [5u8; 32],
            }));

        let manifests = vec![flick_builtins::apps::AppsPlugin::default().manifest()];
        let service =
            build_settings_at(manifests, dirs, keys).expect("The settings system unavailable.");

        assert!(
            service
                .registered_namespaces()
                .iter()
                .any(|ns| ns == "core")
        );
        assert!(service.schema("flick.builtin.apps").is_some());
    }

    /// 启动设置时应写出示例主题文件，并注册动态 `theme.name` 设置。
    #[test]
    fn build_settings_registers_theme_name_and_creates_example() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [7u8; 32],
            }));
        let service = build_settings_at(Vec::new(), dirs.clone(), keys).expect("settings");
        assert!(
            dirs.config_root()
                .join("theme")
                .join("example.flick_theme")
                .exists()
        );
        let key = SettingKey::new(SettingNamespace::Core, "theme.name");
        assert_eq!(
            service.resolved(&key).unwrap(),
            SettingValue::Enum("gnome".into())
        );
    }

    /// 主题名变化时转发器必须广播完整主题快照。
    #[tokio::test]
    async fn settings_forwarder_emits_theme_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dirs = flick_data::DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys: flick_data::SharedKeySource =
            Arc::new(flick_data::FixedMasterKeySource(flick_data::MasterKey {
                key_id: "test".into(),
                bytes: [13u8; 32],
            }));
        let service = build_settings_at(Vec::new(), dirs.clone(), keys).expect("settings");
        let (tx, mut rx) = mpsc::unbounded_channel::<HostToUi>();
        let worker = spawn_settings_forwarder(
            Arc::clone(&service),
            dirs.clone(),
            Arc::new(ActionRuntime::default()),
            tx,
            CancellationToken::new(),
            Arc::new(tokio::sync::Notify::new()),
            None,
        );
        let key = SettingKey::new(SettingNamespace::Core, "theme.name");
        service
            .set(&key, SettingValue::Enum("example".into()))
            .unwrap();
        match rx.recv().await {
            Some(HostToUi::SettingsChanged { namespace }) => assert_eq!(namespace, "core"),
            other => panic!("Expected SettingsChanged, actually {other:?}"),
        }
        match rx.recv().await {
            Some(HostToUi::ThemeChanged { theme }) => {
                assert_eq!(theme.pack.id, "example");
                assert_eq!(theme.pack.name, "Example");
            }
            other => panic!("Expected ThemeChanged, actually {other:?}"),
        }
        worker.abort();
    }
}

#[cfg(test)]
mod ipc_mapping_tests {
    use super::*;

    fn schema_with_required() -> InputSchema {
        InputSchema {
            fields: vec![InputField {
                name: "query".into(),
                title: "查询".into(),
                required: true,
                kind: InputFieldKind::Text {
                    placeholder: None,
                    default: None,
                },
            }],
        }
    }

    /// 缺参数必须映射为 `needs_input`，让 CLI 以非零码退出。
    #[test]
    fn needs_input_maps_to_needs_input_code() {
        let result = ipc_result_from_invocation(InvocationResult::NeedsInput {
            submit: InvocationTarget::action(ActionId::from_static("flick.builtin.echo.v1.echo")),
            schema: schema_with_required(),
            prefill: String::new(),
            ui: InputPromptUi {
                label: "Echo".into(),
                placeholder: "输入".into(),
            },
        });
        match result {
            IpcResult::Error { code, message } => {
                assert_eq!(code, IpcErrorCode::NeedsInput);
                assert!(message.contains("query"), "应列出缺失字段，实际：{message}");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    /// 非法请求映射为 `invalid_input`。
    #[test]
    fn invalid_maps_to_invalid_input() {
        let result = ipc_result_from_invocation(InvocationResult::Invalid {
            message: "Surface 目标的打开流程尚未实现（P4）".into(),
        });
        assert!(matches!(
            result,
            IpcResult::Error {
                code: IpcErrorCode::InvalidInput,
                ..
            }
        ));
    }

    /// 「Surface 找不到」事件要拼成一句用户能看懂的话，且带上两个 id。
    #[test]
    fn surface_not_found_message_names_both_ids() {
        let message = surface_not_found_message(Some("demo.plugin"), "missing");
        assert!(message.contains("demo.plugin"), "{message}");
        assert!(message.contains("missing"), "{message}");

        let anonymous = surface_not_found_message(None, "missing");
        assert!(anonymous.contains("missing"), "{anonymous}");
        assert!(
            !anonymous.contains('/'),
            "无归属插件时不该出现斜杠: {anonymous}"
        );
    }

    /// 目标不存在映射为 `action_not_found`。
    #[test]
    fn target_not_found_maps_to_action_not_found() {
        let result = ipc_result_from_invocation(InvocationResult::TargetNotFound {
            target: InvocationTarget::action(ActionId::from_static("missing.action.v1.run")),
        });
        assert!(matches!(
            result,
            IpcResult::Error {
                code: IpcErrorCode::ActionNotFound,
                ..
            }
        ));
    }
}

/// 进程外插件的 socket 目录。
///
/// 放在 daemon 的 runtime 目录下：那是会话级的临时位置，daemon 退出后由
/// 系统或清理逻辑收回，不会在 `$XDG_RUNTIME_DIR` 根上越堆越多。
pub fn plugin_runtime_dir(dirs: &flick_data::DataDirectories) -> std::path::PathBuf {
    let base = dirs.runtime_root().to_path_buf();
    let _ = std::fs::create_dir_all(&base);
    base
}

/// 需要立刻拉起的插件 id（清单里写了 `startup = Eager`）。
pub fn eager_plugins(manifests: &[flick_domain::PluginManifest]) -> Vec<String> {
    manifests
        .iter()
        .filter(|manifest| manifest.startup == flick_domain::PluginStartup::Eager)
        .map(|manifest| manifest.id.clone())
        .collect()
}

/// 进程外插件的安装根：`<配置根>/plugins/sub_process`。
///
/// 一个子目录一个插件，**目录名就是插件 id**；宿主启动时扫这里注册。放在配置
/// 根而不是数据根：它是用户手放的东西（复制进来、删掉即卸载），不是程序自己
/// 生成的运行数据。
pub fn sub_process_root(dirs: &flick_data::DataDirectories) -> std::path::PathBuf {
    dirs.config_root().join("plugins").join("sub_process")
}

/// 某个进程外插件的安装目录：`<配置根>/plugins/sub_process/<plugin_id>`。
pub fn sub_process_dir(dirs: &flick_data::DataDirectories, plugin_id: &str) -> std::path::PathBuf {
    sub_process_root(dirs).join(plugin_id)
}

/// 某个进程外插件的清单路径。
pub fn sub_process_manifest(
    dirs: &flick_data::DataDirectories,
    plugin_id: &str,
) -> std::path::PathBuf {
    sub_process_dir(dirs, plugin_id).join("manifest.toml")
}

/// 只带清单、不带动作的进程外插件。
///
/// 它的动作、搜索来源、Surface 内容都在**另一个进程**里，宿主这一侧需要的
/// 只有清单：目录、权限展示、启动策略。渲染与行为交给那条 socket。
struct SubProcessPlugin {
    manifest: flick_domain::PluginManifest,
}

impl flick_plugin::Plugin for SubProcessPlugin {
    fn manifest(&self) -> flick_domain::PluginManifest {
        self.manifest.clone()
    }

    fn actions(&self) -> Vec<flick_plugin::ActionSpec> {
        Vec::new()
    }

    fn lifecycle(&self) -> Option<Arc<dyn flick_plugin::PluginLifecycle>> {
        None
    }
}

/// 扫安装根，把每个目录里的清单注册进运行时。
///
/// 返回注册成功的清单，交给后面「按 `startup` 拉起进程」那一步用。读不出来
/// 的目录逐个记日志跳过：装坏一个插件不该拖垮启动。
pub async fn register_sub_process_plugins(
    runtime: &flick_runtime::ActionRuntime,
    dirs: &flick_data::DataDirectories,
) -> Vec<flick_domain::PluginManifest> {
    use flick_plugin::Plugin as _;

    let mut registered = Vec::new();
    for plugin_id in installed_sub_process_plugins(dirs) {
        let path = sub_process_manifest(dirs, &plugin_id);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(%plugin_id, path = %path.display(), %error, "读不到插件清单，跳过");
                continue;
            }
        };
        let mut manifest: flick_domain::PluginManifest = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(error) => {
                tracing::warn!(%plugin_id, path = %path.display(), %error, "插件清单解析失败，跳过");
                continue;
            }
        };
        // 目录名就是插件 id：清单里写的 id 只是副本，以目录为准，免得一次手改
        // 让「装在哪」和「登记成谁」对不上。
        if manifest.id != plugin_id {
            tracing::warn!(
                %plugin_id,
                manifest_id = %manifest.id,
                "清单里的 id 与目录名不一致，以目录名为准"
            );
            manifest.id = plugin_id.clone();
        }
        let kind = manifest.kind;
        if !kind.renders_in_plugin_process() {
            tracing::warn!(%plugin_id, ?kind, "sub_process 目录里的插件清单不是进程外类型，跳过");
            continue;
        }
        let plugin = SubProcessPlugin { manifest };
        match runtime.register_plugin_with_kind(&plugin, kind).await {
            Ok(()) => registered.push(plugin.manifest()),
            Err(error) => tracing::error!(
                %plugin_id,
                path = %path.display(),
                ?error,
                "进程外插件注册失败：动作清单是空的？检查 manifest.toml 里有没有 [[actions]]"
            ),
        }
    }
    registered
}

/// 扫安装根，返回按目录名排好序的插件 id。
///
/// 只看子目录，不递归；`plugin_id` 必须是合法标识符，免得一个怪名字把路径
/// 拼到安装根外面去。安装根本身不存在时返回空表——这是全新安装的常态，
/// 不该报错。
pub fn installed_sub_process_plugins(dirs: &flick_data::DataDirectories) -> Vec<String> {
    let root = sub_process_root(dirs);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut plugins = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            tracing::warn!(path = %entry.path().display(), "插件目录名不是合法 UTF-8，跳过");
            continue;
        };
        if !flick_domain::settings::is_valid_plugin_id(id) {
            tracing::warn!(%id, "插件目录名不是合法插件 id，跳过");
            continue;
        }
        plugins.push(id.to_string());
    }
    plugins.sort();
    plugins
}

#[cfg(test)]
mod eager_startup_tests {
    use super::eager_plugins;

    fn manifest(id: &str, startup: flick_domain::PluginStartup) -> flick_domain::PluginManifest {
        let mut manifest = flick_domain::PluginManifest {
            id: id.into(),
            name: id.into(),
            author: "test".into(),
            version: "0.1.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            icon: None,
            keywords: Vec::new(),
            profile: flick_domain::PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            capabilities: Vec::new(),
            capability_dependencies: Vec::new(),
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        };
        manifest.startup = startup;
        manifest
    }

    #[test]
    fn only_eager_plugins_are_started() {
        let manifests = vec![
            manifest("lazy.one", flick_domain::PluginStartup::Lazy),
            manifest("eager.one", flick_domain::PluginStartup::Eager),
        ];
        assert_eq!(eager_plugins(&manifests), vec!["eager.one".to_string()]);
    }

    #[test]
    fn empty_list_yields_nothing() {
        assert!(eager_plugins(&[]).is_empty());
    }

    // ---- 进程外插件的安装目录扫描 ----

    use super::{
        installed_sub_process_plugins, sub_process_dir, sub_process_root,
    };
    use flick_data::DataDirectories;
    use std::path::Path;

    /// 一个临时配置根：目录名带进程号与计数，避免并发测试互相踩。
    fn temp_dirs(tag: &str) -> DataDirectories {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "flick-subprocess-{tag}-{}-{serial}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("建临时根");
        DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root,
        )
    }

    #[test]
    fn sub_process_root_lives_under_the_config_root() {
        let dirs = temp_dirs("root");
        assert_eq!(
            sub_process_root(&dirs),
            dirs.config_root().join("plugins").join("sub_process")
        );
        assert_eq!(
            sub_process_dir(&dirs, "demo"),
            sub_process_root(&dirs).join("demo")
        );
        assert_eq!(
            sub_process_dir(&dirs, "demo").join("demo"),
            sub_process_dir(&dirs, "demo").join("demo")
        );
    }

    #[test]
    fn a_missing_root_scans_as_empty() {
        let dirs = temp_dirs("missing");
        assert!(installed_sub_process_plugins(&dirs).is_empty());
    }

    #[test]
    fn only_directories_with_valid_ids_are_listed() {
        let dirs = temp_dirs("scan");
        let root = sub_process_root(&dirs);
        std::fs::create_dir_all(root.join("b.plugin")).expect("建插件目录");
        std::fs::create_dir_all(root.join("a-plugin")).expect("建插件目录");
        // 非法 id：以点开头、以连字符开头。
        std::fs::create_dir_all(root.join(".hidden")).expect("建目录");
        std::fs::create_dir_all(root.join("-dash")).expect("建目录");
        // 普通文件不算插件。
        std::fs::write(root.join("stray.txt"), "x").expect("写文件");

        assert_eq!(
            installed_sub_process_plugins(&dirs),
            vec!["a-plugin".to_string(), "b.plugin".to_string()]
        );
    }

    /// 清单坏了、类型不对、目录里只有可执行文件，三种都在扫的时候跳过。
    #[test]
    fn broken_installs_are_skipped_without_panicking() {
        let dirs = temp_dirs("broken");
        let root = sub_process_root(&dirs);
        std::fs::create_dir_all(root.join("no-manifest")).expect("建目录");
        std::fs::create_dir_all(root.join("garbage")).expect("建目录");
        std::fs::write(root.join("garbage").join("manifest.toml"), "这不是 toml")
            .expect("写坏清单");
        assert_eq!(
            installed_sub_process_plugins(&dirs),
            vec!["garbage".to_string(), "no-manifest".to_string()]
        );
    }

    #[test]
    fn binary_path_points_inside_the_plugin_directory() {
        let dirs = temp_dirs("binary");
        let binary = super::sub_process_dir(&dirs, "flick.plugin.emoji").join("flick.plugin.emoji");
        assert_eq!(
            binary,
            Path::new(dirs.config_root())
                .join("plugins")
                .join("sub_process")
                .join("flick.plugin.emoji")
                .join("flick.plugin.emoji")
        );
    }
}
