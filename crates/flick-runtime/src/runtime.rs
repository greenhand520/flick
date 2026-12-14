//! ActionRuntime — 编排路由、调用和生命周期。

use crate::registry::ActionRegistry;
use flick_domain::settings::{ConfigSnapshot, SettingSecretReader};
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionInput, ActionOutcome, ActionRequest,
    ConcurrencyPolicy, DependencyStatus, InputContext, InputType, InvocationId, PluginContext,
    PluginPaths, PluginPlatform, PluginRegistrationFailure, QueryGeneration, RouteItem,
    SearchProviderDescriptor, SurfaceSessionId,
};
use flick_platform::{NoopNotifier, PluginPlatformFacade, UrlOpener};
use flick_search::ProviderHandle;
use flick_plugin::{
    ActionHandler, Plugin, PluginLifecycle, PluginRegistrationError, SettingsProvider,
    SurfaceSession,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// 把 tokio 的取消令牌适配为领域层的取消句柄。
struct TokioCancellation(CancellationToken);

#[async_trait::async_trait]
impl flick_domain::Cancellation for TokioCancellation {
    fn cancel(&self) {
        self.0.cancel();
    }

    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    async fn cancelled(&self) {
        self.0.cancelled().await;
    }
}

/// 搜索阶段单个 Action 最多展开多少条执行项（设计文档 §7.4 / §9 约束 8）。
pub const MAX_EXECUTION_ITEMS_PER_ACTION: usize = 20;

/// 搜索阶段调用单个 Action 的截止时间（毫秒）。
///
/// 由宿主固定，插件不能通过 manifest 或 descriptor 延长（设计文档 §9 约束 9）。
pub const SEARCH_INVOKE_TIMEOUT_MS: u64 = 150;

/// 单个搜索 Provider 的执行上限（毫秒）。
///
/// 与 [`SEARCH_INVOKE_TIMEOUT_MS`] 同值：两者都在首屏路径上，叠加后最坏
/// 仍是 150ms 量级（Provider 之间并发）。超时的 Provider 本次查询静默缺席，
/// 不阻塞其它结果。
pub const SEARCH_PROVIDER_TIMEOUT_MS: u64 = 150;

/// 把 `file://` URI 转为本地路径；非该前缀或含非法字符时返回 `None`。
///
/// 只做最小编码处理：去掉 `file://`、`file://localhost` 前缀，并做一次
/// 常见百分号解码（`%20` 等），不引入 URL 解析依赖。
///
/// 公开是给插件层复用（`flick.builtin.apps` 把附件 URI 转成启动参数），
/// 避免在插件里复制一套解码逻辑。
pub fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let decoded = percent_decode(rest);
    (!decoded.is_empty()).then(|| std::path::PathBuf::from(decoded))
}

/// 极简百分号解码，仅覆盖路径中常见的转义；非法序列按原样保留。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 调用入口的显式输入归一化：`PathCandidate` 若指向真实存在的文件/文件夹，
/// 升级为 `InputType::File` 并回填 `FileInput.is_dir`（设计文档「搜索匹配算法」§2.3）。
///
/// 只在真正的调用入口执行一次 `stat`；搜索阶段（`ActionSource::SearchRoute`）
/// 跳过，保持「匹配阶段无 I/O」。
fn normalize_path_input(input: &mut ActionInput) {
    if input.kind != InputType::PathCandidate {
        return;
    }
    let raw = input
        .files
        .first()
        .map(|file| file.uri.clone())
        .unwrap_or_else(|| input.text.clone());
    let Some(path) = uri_to_path(&raw) else {
        return;
    };
    let Ok(metadata) = std::fs::metadata(&path) else {
        return;
    };
    input.kind = InputType::File;
    if let Some(file) = input.files.first_mut() {
        file.is_dir = metadata.is_dir();
    }
}

/// 活动调用映射中的条目。
///
/// 仅存储 [`CancellationToken`]，以便外部调用方
/// 能够请求取消。 [`tokio::task::JoinHandle`] 则保留在
/// `invoke()` 局部，并在 `tokio::select!` 中等待。
struct ActiveEntry {
    cancel_token: CancellationToken,
    /// 该条目对应的动作；`Exclusive` 门禁据此识别「同动作已有调用在途」。
    action_id: ActionId,
}

/// `active` 表的自动清理守卫。
///
/// `invoke()` 可能在 `tokio::select!` 中途被丢弃（例如搜索阶段的 `JoinSet`
/// 被 abort）。此时函数末尾的清理代码不会执行，`InvocationId` 会残留在
/// `active` 表中泄漏取消令牌。把清理放进 `Drop`，保证无论正常返回还是 future
/// 被丢弃都能移除条目。
struct ActiveGuard {
    /// 与 `InvocationCore::active` 共享的活动调用表。
    active: Arc<tokio::sync::Mutex<HashMap<InvocationId, ActiveEntry>>>,
    /// 需要移除的调用标识。
    invocation_id: InvocationId,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let active = Arc::clone(&self.active);
        let invocation_id = self.invocation_id;
        // 绝大多数情况可以立刻拿到锁。
        if let Ok(mut map) = active.try_lock() {
            map.remove(&invocation_id);
            return;
        }
        // 锁被占用：交给后台任务异步移除。没有运行时上下文时只能放弃
        // （此时进程正在退出或测试已结束，残留无实际影响）。
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                active.lock().await.remove(&invocation_id);
            });
        }
    }
}

/// 一个活动 Surface 会话的运行时状态。
struct SurfaceSessionState {
    session: SurfaceSession,
}

/// Flick 运行时。
///
/// 将 [`ActionRegistry`] 保存在 `Arc<RwLock<_>>` 之后，以便
/// 在任务之间共享，并允许动态重新注册。
///
/// 活动调用记录在 `tokio::sync::Mutex<HashMap>` 中，
/// 因此可以从任意任务中取消它们。
/// 默认运行时用的链接打开器：什么都不做。
///
/// 宿主没注入平台之前（含所有单测），插件调用 `open_url` 只是空转，
/// 不会替开发者拉起浏览器；daemon 启动后用 `set_platform` 换成系统实现。
struct SilentUrlOpener;

impl UrlOpener for SilentUrlOpener {
    fn open(&self, _url: &str) -> Result<(), String> {
        Ok(())
    }
}

pub struct ActionRuntime {
    registry: Arc<RwLock<ActionRegistry>>,
    active: Arc<tokio::sync::Mutex<HashMap<InvocationId, ActiveEntry>>>,
    /// 活动 Surface 会话映射（会话 id → 状态）。
    surface_sessions: Arc<RwLock<HashMap<SurfaceSessionId, SurfaceSessionState>>>,
    /// 搜索代次取消槽：记录当前搜索代次与其取消令牌。
    search_cancel: std::sync::Mutex<Option<(QueryGeneration, CancellationToken)>>,
    /// 设置快照提供者；`None` 表示设置系统不可用（所有调用拿到空快照）。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    /// secret 读取器；`None` 时 `ctx.secret()` 恒为 `None`。
    secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
    /// 插件目录提供者；构造时注入，插件动作始终可用。
    paths: Arc<dyn PluginPaths>,
    /// 插件目录快照；注册与依赖解析后刷新，仅供宿主主页快照聚合读取。
    /// 不注入插件上下文——插件无法枚举宿主已装插件（硬约束 C3）。
    catalog: Arc<std::sync::RwLock<Arc<crate::catalog::CatalogSnapshot>>>,
    /// 原生 Surface 元数据快照；由注册方注入，供目录快照重建使用。
    native_surface_meta:
        Arc<std::sync::RwLock<HashMap<(String, String), flick_domain::NativeSurfaceMeta>>>,
    /// 宿主当前主题；新建插件上下文时复制。
    theme: std::sync::RwLock<flick_domain::ThemeMode>,
    /// 可选插件数据存储；注入后每个上下文都会携带。
    plugin_data: std::sync::RwLock<Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>>,
    /// 宿主注入的平台能力；可在运行时追加，构造上下文时取快照。
    platform: std::sync::RwLock<Option<Arc<dyn PluginPlatform>>>,
    /// 设置变更监听的守护任务；重复激活时先取消旧的，避免叠加订阅。
    lifecycle_watchers: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// 本次进程内的插件注册失败记录。
    ///
    /// 使用同步 `Mutex`：写入只发生在注册路径，临界区不 `.await`。
    registration_failures: std::sync::Mutex<Vec<PluginRegistrationFailure>>,
}

/// 一次动作调用所需的最小运行时上下文。
///
/// 抽出来是为了让调用逻辑能被 `tokio::task::JoinSet::spawn`：
/// `JoinSet` 要求任务 `'static`，而 `&ActionRuntime` 不是。
#[derive(Clone)]
struct InvocationCore {
    /// 动作注册表。
    registry: Arc<RwLock<ActionRegistry>>,
    /// 活动调用表（用于外部取消）。
    active: Arc<tokio::sync::Mutex<HashMap<InvocationId, ActiveEntry>>>,
    /// 设置快照提供者（与运行时共享）。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    /// secret 读取器（与运行时共享）。
    secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
    /// 插件目录提供者（与运行时共享）。
    paths: Arc<dyn PluginPaths>,
    /// 宿主当前主题快照。
    theme: flick_domain::ThemeMode,
    /// 插件数据存储快照。
    plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    /// 宿主平台能力快照。
    platform: Option<Arc<dyn PluginPlatform>>,
}

/// 单次能力调用链的最大嵌套层数。
///
/// 能力调用是同步 `await` 的，递归会直接吃光线程栈；正常组合（A 用 B、
/// B 用 C）远小于此，超出即视为插件写出了递归。
pub const MAX_CAPABILITY_DEPTH: u32 = 8;

/// 能力解析所需的运行时快照。
///
/// 与 [`InvocationCore`] 同源：都是把 `Arc` 字段克隆出来，让解析能离开
/// `&ActionRuntime` 进入任意任务，并在提供方的 handler 里继续注入调用器。
#[derive(Clone)]
struct CapabilityKernel {
    /// 动作与能力注册表。
    registry: Arc<RwLock<ActionRegistry>>,
    /// 设置快照提供者。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    /// secret 读取器。
    secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
    /// 插件目录提供者。
    paths: Arc<dyn PluginPaths>,
    /// 宿主当前主题快照。
    theme: flick_domain::ThemeMode,
    /// 插件数据存储快照。
    plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    /// 宿主平台能力快照。
    platform: Option<Arc<dyn PluginPlatform>>,
}

/// 绑定到某个调用方插件的能力调用器。
///
/// 插件只能表达「调用哪个能力、传什么输入」；调用方身份与已用深度都由
/// 宿主持有，插件无法伪造成别的插件去绕过依赖声明。
struct RuntimeCapabilityInvoker {
    kernel: CapabilityKernel,
    /// 调用方插件 id。
    caller: String,
    /// 当前已用的调用层数。
    depth: u32,
}

impl CapabilityKernel {
    /// 构造插件上下文：注入设置快照、secret、主题、数据存储与调用器。
    ///
    /// `depth` 是当前上下文已用的能力调用层数：动作入口为 0，提供方 handler
    /// 内为调用方深度 + 1。
    fn context_for(
        &self,
        cancellation: CancellationToken,
        plugin_id: &str,
        depth: u32,
    ) -> PluginContext {
        let settings = match self.settings.read().unwrap().as_ref() {
            Some(provider) => provider.snapshot(plugin_id),
            None => ConfigSnapshot::empty(),
        };
        let mut context = PluginContext::new(
            Arc::new(TokioCancellation(cancellation)),
            settings,
            plugin_id,
            Arc::clone(&self.paths),
        )
        .with_secrets(self.secrets.read().unwrap().clone())
        .with_theme(self.theme)
        .with_capability_invoker(Some(Arc::new(RuntimeCapabilityInvoker {
            kernel: self.clone(),
            caller: plugin_id.to_string(),
            depth,
        })));
        if let Some(data) = self.plugin_data.clone() {
            context = context.with_data(data);
        }
        if let Some(platform) = self.platform.clone() {
            context = context.with_platform(Some(platform));
        }
        context
    }

    /// 门禁 + 超时执行一次能力调用。
    ///
    /// 门禁顺序：已用深度 → 能力存在 → 调用方已声明依赖 → 主版本兼容
    /// → `plugin_callable` → 提供方可用 → 超时执行。执行上下文以**提供方**
    /// 身份构造，因此提供方读到的是自己的设置、secret 与数据目录。
    async fn resolve(
        &self,
        caller_plugin_id: &str,
        request: &flick_domain::CapabilityRequest,
        depth: u32,
    ) -> Result<flick_domain::CapabilityResponse, flick_domain::CapabilityError> {
        use flick_domain::CapabilityError;
        if depth > MAX_CAPABILITY_DEPTH {
            return Err(CapabilityError::DepthExceeded { depth });
        }
        let entry = {
            let registry = self.registry.read().await;
            let entry = registry
                .capability(&request.capability)
                .cloned()
                .ok_or_else(|| CapabilityError::UnknownCapability {
                    id: request.capability.to_string(),
                })?;
            let declared = registry.capability_dependency(caller_plugin_id, &request.capability);
            if declared.is_none() {
                return Err(CapabilityError::NotDeclared {
                    caller: caller_plugin_id.to_string(),
                    capability: request.capability.to_string(),
                });
            }
            if let Some(required) = declared.and_then(|dependency| dependency.version) {
                if !required.is_compatible_with(entry.descriptor.version) {
                    return Err(CapabilityError::VersionMismatch {
                        id: request.capability.to_string(),
                        requested: required.major,
                        provided: entry.descriptor.version.major,
                    });
                }
            }
            if !entry.descriptor.plugin_callable {
                return Err(CapabilityError::NotCallable {
                    id: request.capability.to_string(),
                });
            }
            if registry.is_unavailable(&entry.provider_plugin_id) {
                return Err(CapabilityError::ProviderUnavailable {
                    plugin_id: entry.provider_plugin_id.clone(),
                });
            }
            entry
        };
        let provider_id = entry.provider_plugin_id.clone();
        let ctx = self.context_for(CancellationToken::new(), &provider_id, depth + 1);
        match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            entry.handler.invoke(request.clone(), ctx),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(CapabilityError::TimedOut {
                id: request.capability.to_string(),
            }),
        }
    }
}

#[async_trait::async_trait]
impl flick_domain::CapabilityInvoker for RuntimeCapabilityInvoker {
    async fn invoke(
        &self,
        capability: flick_domain::CapabilityId,
        input: flick_domain::ActionInput,
    ) -> Result<flick_domain::ActionOutcome, flick_domain::CapabilityError> {
        let request = flick_domain::CapabilityRequest { capability, input };
        let response = self.kernel.resolve(&self.caller, &request, self.depth).await?;
        Ok(response.output)
    }
}

impl ActionRuntime {
    /// 创建一个具有空注册表的新运行时。
    ///
    /// `host_info` 仍为构造入参，用于装入带 `NoopNotifier` 的默认平台门面；
    /// 宿主启动后可调用 [`Self::set_platform`] 换成通知器可用的门面。
    pub fn new(host_info: Arc<flick_domain::HostInfo>, paths: Arc<dyn PluginPaths>) -> Self {
        // 测试直接驱动内置插件时会走到 `open_url`，这里放一个**空实现**：
        // 默认运行时不该替用户拉起浏览器。daemon 会在启动后用
        // `set_platform` 换成带系统实现的门面。
        let default_platform: Arc<dyn PluginPlatform> = Arc::new(
            PluginPlatformFacade::with_url_opener(
                Arc::clone(&host_info),
                Arc::new(NoopNotifier),
                Arc::new(SilentUrlOpener),
            ),
        );
        Self {
            registry: Arc::new(RwLock::new(ActionRegistry::new())),
            active: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            surface_sessions: Arc::new(RwLock::new(HashMap::new())),
            search_cancel: std::sync::Mutex::new(None),
            settings: Arc::new(std::sync::RwLock::new(None)),
            secrets: Arc::new(std::sync::RwLock::new(None)),
            paths,
            catalog: Arc::new(std::sync::RwLock::new(Arc::new(
                crate::catalog::CatalogSnapshot::default(),
            ))),
            native_surface_meta: Arc::new(std::sync::RwLock::new(HashMap::new())),
            theme: std::sync::RwLock::new(flick_domain::ThemeMode::Dark),
            plugin_data: std::sync::RwLock::new(None),
            platform: std::sync::RwLock::new(Some(default_platform)),
            lifecycle_watchers: std::sync::Mutex::new(Vec::new()),
            registration_failures: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// 克隆出一次调用所需的最小上下文。
    fn core(&self) -> InvocationCore {
        InvocationCore {
            registry: Arc::clone(&self.registry),
            active: Arc::clone(&self.active),
            settings: Arc::clone(&self.settings),
            secrets: Arc::clone(&self.secrets),
            paths: Arc::clone(&self.paths),
            theme: self.theme(),
            plugin_data: self.plugin_data_store(),
            platform: self.platform(),
        }
    }

    /// 克隆出能力解析所需的运行时快照。
    fn capability_kernel(&self) -> CapabilityKernel {
        CapabilityKernel {
            registry: Arc::clone(&self.registry),
            settings: Arc::clone(&self.settings),
            secrets: Arc::clone(&self.secrets),
            paths: Arc::clone(&self.paths),
            theme: self.theme(),
            plugin_data: self.plugin_data_store(),
            platform: self.platform(),
        }
    }

    /// 注入宿主平台能力；随后新建的插件上下文即可通过 `ctx.platform()` 使用。
    pub fn set_platform(&self, platform: Arc<dyn PluginPlatform>) {
        if let Ok(mut current) = self.platform.write() {
            *current = Some(platform);
        }
    }

    /// 读取宿主平台能力快照。
    pub fn platform(&self) -> Option<Arc<dyn PluginPlatform>> {
        self.platform
            .read()
            .map(|guard| guard.clone())
            .unwrap_or(None)
    }

    /// 更新宿主主题；随后新建的插件上下文会使用新主题。
    pub fn set_theme(&self, theme: flick_domain::ThemeMode) {
        if let Ok(mut current) = self.theme.write() {
            *current = theme;
        }
    }

    /// 读取宿主当前主题。
    pub fn theme(&self) -> flick_domain::ThemeMode {
        self.theme
            .read()
            .map(|theme| *theme)
            .unwrap_or(flick_domain::ThemeMode::Dark)
    }

    /// 注入原生 Surface 元数据并刷新插件目录快照。
    ///
    /// 声明式 UI 删除后，Surface 展示信息由原生注册表提供；这里保存宿主侧快照，
    /// 供后续 `refresh_catalog` 重建目录。
    pub fn set_native_surface_metadata(
        &self,
        entries: Vec<(String, String, flick_domain::NativeSurfaceMeta)>,
    ) {
        {
            let mut guard = self
                .native_surface_meta
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.clear();
            for (plugin_id, surface_id, meta) in entries {
                guard.insert((plugin_id, surface_id), meta);
            }
        }
        if let Ok(registry) = self.registry.try_read() {
            self.refresh_catalog(&registry);
        }
    }

    /// 按 `(plugin_id, surface_id)` 读取原生 Surface 元数据。
    pub fn native_surface_meta(
        &self,
        plugin_id: &str,
        surface_id: &str,
    ) -> Option<flick_domain::NativeSurfaceMeta> {
        self.native_surface_meta
            .read()
            .ok()
            .and_then(|guard| {
                guard
                    .get(&(plugin_id.to_string(), surface_id.to_string()))
                    .cloned()
            })
    }

    /// 注入插件数据存储；随后新建的插件上下文都会携带它。
    pub fn set_plugin_data_store(
        &self,
        store: Arc<dyn flick_domain::plugin_data::PluginDataStore>,
    ) {
        if let Ok(mut slot) = self.plugin_data.write() {
            *slot = Some(store);
        }
    }

    /// 读取当前插件数据存储。
    pub fn plugin_data_store(&self) -> Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>> {
        self.plugin_data.read().ok().and_then(|slot| slot.clone())
    }

    /// 注入使用频率存储（由 Application 层提供）；用于搜索结果里的 frecency 加成。
    /// 使用 `try_write` 而非 `write().await`：该方法保持同步即可在协调器构造时调用，
    /// 且启动阶段注册表不会处于竞争写状态。
    pub fn set_usage_store(&self, store: Arc<dyn flick_domain::UsageStore>) {
        if let Ok(mut registry) = self.registry.try_write() {
            registry.set_usage_store(store);
        } else {
            tracing::warn!("failed to persist usage frequency: registry is being written");
        }
    }

    /// 注入设置快照提供者（由 daemon 适配 `SettingsService` 得到）。
    pub fn set_settings_provider(&self, provider: Arc<dyn SettingsProvider>) {
        *self.settings.write().unwrap() = Some(provider);
    }

    /// 注入 secret 读取器（实时解密，不进入快照）。
    pub fn set_settings_secrets(&self, reader: Arc<dyn SettingSecretReader>) {
        *self.secrets.write().unwrap() = Some(reader);
    }

    /// 解析某插件当前的设置快照；无 provider 时返回空快照。
    fn snapshot_for(&self, plugin_id: &str) -> ConfigSnapshot {
        match self.settings.read().unwrap().as_ref() {
            Some(provider) => provider.snapshot(plugin_id),
            None => ConfigSnapshot::empty(),
        }
    }

    /// 构造一个带设置快照的插件上下文。
    fn context_with(&self, cancellation: CancellationToken, plugin_id: &str) -> PluginContext {
        self.capability_kernel()
            .context_for(cancellation, plugin_id, 0)
    }

    /// 订阅某插件的设置变更。
    ///
    /// 首次 `borrow()` 即当前快照；之后每次该命名空间 revision 变化推送新快照。
    /// 未注入 provider 时返回一个只含空快照、不再更新的接收端。
    pub fn watch_settings(&self, plugin_id: &str) -> tokio::sync::watch::Receiver<ConfigSnapshot> {
        let (tx, rx) = tokio::sync::watch::channel(self.snapshot_for(plugin_id));
        if let Some(provider) = self.settings.read().unwrap().clone() {
            let sender = Arc::new(tx);
            provider.subscribe(
                plugin_id,
                Arc::new(move |snapshot| {
                    // 无接收者时 send 失败，属正常情况。
                    let _ = sender.send(snapshot);
                }),
            );
        }
        rx
    }

    /// 将一个动作挂到指定插件下（测试与嵌入场景用）。
    ///
    /// 所有动作都必须归属插件；若该插件尚未注册，会创建一个最小的
    /// manifest。生产代码应优先使用 [`Self::register_plugin`]。
    pub async fn register_action(
        &self,
        plugin_id: impl Into<String>,
        descriptor: ActionDescriptor,
        handler: Arc<dyn ActionHandler>,
    ) {
        let mut reg = self.registry.write().await;
        reg.register_action(plugin_id.into(), descriptor, handler);
        // 与 `register_plugin` 保持一致：catalog 是读侧视图，写完必须重建，
        // 否则主页与 `doctor` 看不到通过此路径注册的动作。
        self.refresh_catalog(&reg);
    }

    /// 异步注册一个插件（委托给内部注册表）。
    ///
    /// 获取注册表上的写锁，在注册期间持有，注册完成后立即释放。
    /// 返回注册过程中出现的任何 [`PluginRegistrationError`]。
    /// 注册一个**自己没有动态搜索来源**的插件。
    ///
    /// 有搜索来源的插件走 [`Self::register_plugin_with_providers`]，
    /// 或者 [`Self::register_plugin_with_search`]。
    pub async fn register_plugin(&self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, Vec::new())
            .await
    }

    /// 注册插件，并一并收编它通过 [`flick_domain::SearchProviderPlugin`]
    /// 自带的动态搜索来源。
    pub async fn register_plugin_with_search<T>(
        &self,
        plugin: &T,
    ) -> Result<(), PluginRegistrationError>
    where
        T: Plugin + flick_domain::SearchProviderPlugin,
    {
        let providers = plugin.search_providers();
        self.register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, providers)
            .await
    }

    /// 注册插件并一并收编它的动态搜索来源。
    ///
    /// 搜索来源走宿主侧的 `SearchProviderPlugin` 扩展 trait：契约层不能引用
    /// `SearchProvider`（签名带 `InputContext` 与 `SearchResult`），所以由调用方
    /// 先把它取出来再传进来。
    pub async fn register_plugin_with_providers(
        &self,
        plugin: &dyn Plugin,
        kind: flick_domain::PluginKind,
        providers: Vec<Arc<dyn flick_domain::SearchProvider>>,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        let result = {
            let mut registry = self.registry.write().await;
            let result = registry.register_plugin_with_providers(plugin, kind, providers);
            self.refresh_catalog(&registry);
            result
        };
        match &result {
            Ok(()) => self.clear_registration_failures(&manifest.id),
            Err(error) => {
                self.report_registration_failure(&manifest.id, &manifest.name, error);
            }
        }
        result
    }

    /// 注册通过 `plugins/plugins.toml` 配置的外部插件。
    ///
    /// 宿主强制把类型标记为 `PluginKind::ExtRust`，与内置插件区分。
    pub async fn register_external_plugin(
        &self,
        plugin: &dyn Plugin,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        let result = {
            let mut registry = self.registry.write().await;
            let result =
                registry.register_plugin_with_kind(plugin, flick_domain::PluginKind::ExtRust);
            self.refresh_catalog(&registry);
            result
        };
        match &result {
            Ok(()) => self.clear_registration_failures(&manifest.id),
            Err(error) => {
                self.report_registration_failure(&manifest.id, &manifest.name, error);
            }
        }
        result
    }

    /// 按指定 `kind` 注册插件。
    ///
    /// 进程外插件（`SubProcess` / `ExtProcess`）的 Surface 由插件自己的进程
    /// 渲染，宿主靠 `kind` 区分，所以它们的注册不能走「内置一律
    /// `BuiltInRust`」那条路。其它 `kind` 用 [`Self::register_plugin`] 或
    /// [`Self::register_external_plugin`] 即可，不必走这里。
    pub async fn register_plugin_with_kind(
        &self,
        plugin: &dyn Plugin,
        kind: flick_domain::PluginKind,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        let result = {
            let mut registry = self.registry.write().await;
            let result = registry.register_plugin_with_kind(plugin, kind);
            self.refresh_catalog(&registry);
            result
        };
        match &result {
            Ok(()) => self.clear_registration_failures(&manifest.id),
            Err(error) => {
                self.report_registration_failure(&manifest.id, &manifest.name, error);
            }
        }
        result
    }

    /// 注入「把动作送进插件进程」的入口。
    ///
    /// 要在注册之前调：注册那一刻动作清单才会被展开成注册项。注册已经做过、
    /// 入口才建好的场合（宿主先读清单建进程表，之后才拿得到拉起方），用
    /// [`Self::attach_remote_actions`] 回来补。
    pub async fn set_remote_action_forwarder(
        &self,
        forwarder: Arc<dyn crate::registry::ActionForwarder>,
    ) {
        let mut registry = self.registry.write().await;
        registry.set_remote_handler(forwarder);
    }

    /// 补齐某个插件清单里声明、却还没注册的动作，返回补了几条。
    ///
    /// 只补缺的：`actions()` 在本进程交过的动作不动。
    pub async fn attach_remote_actions(&self, plugin_id: &str) -> usize {
        let mut registry = self.registry.write().await;
        let added = registry.attach_remote_actions(plugin_id);
        if added > 0 {
            self.refresh_catalog(&registry);
        }
        added
    }

    /// 返回当前 catalog 快照的共享句柄。
    ///
    /// catalog 在注册与依赖解析后由 [`ActionRuntime::refresh_catalog`] 重建，
    /// 这里只做一次 `Arc::clone`，不重新计算。主页快照聚合用它枚举插件与动作。
    pub fn catalog_snapshot(&self) -> Arc<crate::catalog::CatalogSnapshot> {
        let guard = self
            .catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(&guard)
    }

    /// 用最新注册表刷新插件目录快照。
    fn refresh_catalog(&self, registry: &ActionRegistry) {
        let surfaces: Vec<(String, flick_domain::SurfaceDescriptor)> = self
            .native_surface_meta
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|((plugin_id, surface_id), meta)| {
                (
                    plugin_id.clone(),
                    flick_domain::SurfaceDescriptor {
                        id: surface_id.clone(),
                        plugin_id: plugin_id.clone(),
                        title: meta.title.clone(),
                        kind: meta.kind,
                        placement: meta.placement,
                        searches: meta.needs_search,
                        settings_surface: meta.settings_surface,
                    },
                )
            })
            .collect();
        let snapshot = registry.catalog_snapshot(surfaces);
        *self.catalog.write().unwrap() = snapshot;
    }

    /// 启动时统一激活所有有生命周期的插件；单个失败只记录，不阻止其它插件。
    ///
    /// 激活成功且设置系统可用时，顺带为该插件订阅设置变更并转发给
    /// [`flick_plugin::PluginLifecycle::on_settings_changed`]。
    pub async fn activate_all_plugins(&self) {
        let lifecycles = {
            let reg = self.registry.read().await;
            reg.plugin_lifecycles()
        };
        // 重复激活时先停掉上一轮的监听任务，避免同一插件叠加多条订阅。
        self.stop_lifecycle_watchers();
        let has_settings = self.settings.read().unwrap().is_some();
        for (plugin_id, lifecycle) in lifecycles {
            let ctx = self.context_with(CancellationToken::new(), &plugin_id);
            if let Err(error) = lifecycle.activate(ctx).await {
                tracing::warn!(%plugin_id, ?error, "plugin activate failed");
                continue;
            }
            if has_settings {
                self.spawn_settings_watcher(plugin_id, lifecycle);
            }
        }
    }

    /// 把某插件的设置变更转发给它的生命周期钩子。
    ///
    /// 初值与 `activate` 看到的是同一份快照，因此丢弃第一次 `borrow`，
    /// 只转发后续变更。回调失败即结束该监听：插件已表示自己处理不了，
    /// 继续推送只会重复失败。
    fn spawn_settings_watcher(&self, plugin_id: String, lifecycle: Arc<dyn PluginLifecycle>) {
        let mut receiver = self.watch_settings(&plugin_id);
        let task = tokio::spawn(async move {
            receiver.borrow_and_update();
            while receiver.changed().await.is_ok() {
                let snapshot = receiver.borrow_and_update().clone();
                if let Err(error) = lifecycle.on_settings_changed(snapshot).await {
                    tracing::warn!(%plugin_id, ?error, "plugin settings hook failed");
                    break;
                }
            }
        });
        self.lifecycle_watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(task);
    }

    fn stop_lifecycle_watchers(&self) {
        let mut watchers = self
            .lifecycle_watchers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for task in watchers.drain(..) {
            task.abort();
        }
    }

    /// 停用所有插件并停止设置监听（宿主退出路径）。
    pub async fn deactivate_all_plugins(&self) {
        self.stop_lifecycle_watchers();
        let lifecycles = {
            let reg = self.registry.read().await;
            reg.plugin_lifecycles()
        };
        for (plugin_id, lifecycle) in lifecycles {
            if let Err(error) = lifecycle.deactivate().await {
                tracing::warn!(%plugin_id, ?error, "plugin deactivate failed");
            }
        }
    }

    /// 解析所有插件的依赖关系并应用到注册表。
    ///
    /// 必需依赖缺失的插件会被标记为不可用，其动作从注册表移除
    /// （不可搜索、不可调用）；manifest 保留以便诊断。返回全部
    /// `DependencyMissing` 错误，不短路。
    pub async fn resolve_dependencies(&self) -> Vec<PluginRegistrationError> {
        let (errors, names) = {
            let mut registry = self.registry.write().await;
            let errors = registry.resolve_dependencies();
            let names: std::collections::HashMap<String, String> = registry
                .plugin_manifests()
                .into_iter()
                .map(|manifest| (manifest.id, manifest.name))
                .collect();
            self.refresh_catalog(&registry);
            (errors, names)
        };
        for error in &errors {
            if let PluginRegistrationError::DependencyMissing { plugin_id } = error {
                let name = names
                    .get(plugin_id)
                    .map(String::as_str)
                    .unwrap_or(plugin_id);
                self.report_registration_failure(plugin_id, name, error);
            }
        }
        errors
    }

    /// 查询某插件的依赖解析结果；未注册或没有依赖时返回空。
    pub async fn dependency_status(&self, plugin_id: &str) -> Vec<DependencyStatus> {
        let registry = self.registry.read().await;
        registry.dependency_status(plugin_id)
    }

    /// 返回目标 Action 所属插件注册时声明的图标（内联 SVG 或路径）。
    ///
    /// 未注册的 Action 或未声明图标的插件返回 `None`。
    pub async fn plugin_icon(&self, action_id: &ActionId) -> Option<String> {
        let registry = self.registry.read().await;
        registry
            .plugin_for_action(action_id)
            .and_then(|manifest| manifest.icon.clone())
    }

    /// 返回所有已注册插件 id（升序）。
    /// 返回全部已注册插件的清单（供宿主注册设置 schema）。
    pub async fn plugin_manifests(&self) -> Vec<flick_domain::PluginManifest> {
        self.registry.read().await.plugin_manifests()
    }

    pub async fn registered_plugin_ids(&self) -> Vec<String> {
        let registry = self.registry.read().await;
        registry.plugin_ids()
    }

    /// 读取本次进程的全部注册失败记录。
    pub fn registration_failures(&self) -> Vec<PluginRegistrationFailure> {
        self.registration_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 返回因依赖缺失被判定不可用的插件 id（升序）。
    pub async fn unavailable_plugin_ids(&self) -> Vec<String> {
        let registry = self.registry.read().await;
        registry
            .plugin_ids()
            .into_iter()
            .filter(|id| registry.is_unavailable(id))
            .collect()
    }

    /// 记一次注册失败，并写一行错误日志。
    ///
    /// 光记不日志是不行的：失败记录只供设置页与主页读，宿主在控制台跑的时候
    /// 什么都看不到——插件装了没生效，用户和开发者都不知道为什么。这里把
    /// 契约层的错误连同原始原因一起打出来，而不是只打翻译过的摘要。
    fn report_registration_failure(
        &self,
        plugin_id: &str,
        name: &str,
        error: &PluginRegistrationError,
    ) {
        tracing::error!(
            plugin_id,
            plugin_name = name,
            error = ?error,
            reason = %Self::registration_failure_summary(error),
            "plugin registration failed"
        );
        self.record_registration_failure(plugin_id, name, error);
    }

    /// 记录一次注册失败；同一插件同一摘要只保留一条。
    fn record_registration_failure(
        &self,
        plugin_id: &str,
        name: &str,
        error: &PluginRegistrationError,
    ) {
        let plugin_id = if plugin_id.trim().is_empty() {
            "unknown".to_string()
        } else {
            plugin_id.to_string()
        };
        let name = if name.trim().is_empty() {
            plugin_id.clone()
        } else {
            name.to_string()
        };
        let summary = Self::registration_failure_summary(error);
        let mut records = self
            .registration_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if records
            .iter()
            .any(|record| record.plugin_id == plugin_id && record.summary == summary)
        {
            return;
        }
        records.push(PluginRegistrationFailure {
            plugin_id,
            name,
            summary,
        });
    }

    /// 清除某插件的失败记录（重新注册成功后调用）。
    fn clear_registration_failures(&self, plugin_id: &str) {
        let mut records = self
            .registration_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records.retain(|record| record.plugin_id != plugin_id);
    }

    /// 把契约层错误翻译成给用户看的中文摘要。
    fn registration_failure_summary(error: &PluginRegistrationError) -> String {
        match error {
            PluginRegistrationError::InvalidManifest { reason }
                if reason.contains("empty plugin id") =>
            {
                "插件 id 不能为空".to_string()
            }
            PluginRegistrationError::InvalidManifest { reason } if reason.contains("author") => {
                "插件 author 不能为空".to_string()
            }
            PluginRegistrationError::InvalidManifest { reason } if reason.contains("itself") => {
                "插件不能依赖自身".to_string()
            }
            PluginRegistrationError::InvalidManifest { reason }
                if reason.contains("duplicate dependency") =>
            {
                "依赖声明重复".to_string()
            }
            PluginRegistrationError::InvalidManifest { reason } => {
                format!("插件声明无效：{reason}")
            }
            PluginRegistrationError::NoActions => "插件未声明任何动作".to_string(),
            PluginRegistrationError::IdCollision {
                plugin_id: Some(_), ..
            } => "动作 id 不能与插件 id 相同".to_string(),
            PluginRegistrationError::IdCollision { action_id, .. } => {
                format!("动作 id 已被占用：{action_id}")
            }
            PluginRegistrationError::PluginIdCollision { plugin_id } => {
                format!("插件 id 已被占用：{plugin_id}")
            }
            PluginRegistrationError::NamespaceViolation { action_id, .. } => {
                format!("动作不属于该插件命名空间：{action_id}")
            }
            PluginRegistrationError::DuplicateSettingKey { key } => {
                format!("设置键重复：{key}")
            }
            PluginRegistrationError::SurfaceIdCollision { surface_id } => {
                format!("Surface id 重复：{surface_id}")
            }
            PluginRegistrationError::DependencyMissing { plugin_id } => {
                format!("缺少必需依赖，插件已停用：{plugin_id}")
            }
        }
    }

    /// 为搜索查询返回匹配的 [`RouteItem`]s。
    ///
    /// 返回前会释放注册表锁。
    pub async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem> {
        let reg = self.registry.read().await;
        reg.search(query, input_kind)
    }

    /// 按完整输入上下文路由；使用 facet 过滤、分层匹配与确定性排序。
    ///
    /// 旧的 [`Self::route`] 保留给尚未迁移的调用方。
    pub async fn route_input(&self, context: &InputContext) -> Vec<RouteItem> {
        let reg = self.registry.read().await;
        reg.search_input(context)
    }

    /// 搜索阶段执行：对所有 `search_invocable` Action **并行**调用。
    ///
    /// 这些 Action 必须只读、无副作用；每个 Action 的结果经
    /// [`execution_route_items`] 归一化为 [`RouteItem`] 执行项。
    /// 错误、超时与取消只记录日志并丢弃，不影响其它 Action。
    ///
    /// 新代次进来时先取消旧代次的在途调用（`generation` 由协调器透传）。
    /// 跨父 Action 的顺序不在这里保证：`JoinSet` 先完成的先返回，
    /// 排序由 Presenter 按父项位置决定。
    /// 返回某动作的可见性；未注册返回 `None`。供「最近使用」判定是否为 `Public`。
    pub async fn action_visibility(
        &self,
        action_id: &ActionId,
    ) -> Option<flick_domain::ActionVisibility> {
        self.registry.read().await.action_visibility(action_id)
    }

    pub async fn search_invoke(
        &self,
        generation: QueryGeneration,
        input: ActionInput,
    ) -> Vec<RouteItem> {
        // 空文本且无附件时无事可做。
        if input.text.trim().is_empty() && input.files.is_empty() && input.image.is_none() {
            return Vec::new();
        }

        // 新代次进来先取消旧代次。
        let parent = self.begin_search_generation(generation);

        let action_ids = {
            let context = InputContext::from_action_input(generation, &input);
            let reg = self.registry.read().await;
            let mut action_ids = reg.search_invocable_for_input(&context);
            // 与 action 候选上限保持一致，避免插件过多时一次性并发打爆宿主（设计文档 §9 风险表）。
            action_ids.truncate(crate::registry::MAX_ACTION_RESULTS);
            action_ids
        };
        if action_ids.is_empty() {
            return Vec::new();
        }

        let core = self.core();
        let mut set = tokio::task::JoinSet::new();
        for action_id in action_ids {
            let core = core.clone();
            let input = input.clone();
            let parent = parent.clone();
            set.spawn(async move {
                let invocation_id = InvocationId::new();
                let request = ActionRequest {
                    invocation_id,
                    action_id: action_id.clone(),
                    input,
                    source: flick_domain::ActionSource::SearchRoute,
                    deadline: flick_domain::Deadline {
                        timeout: std::time::Duration::from_millis(SEARCH_INVOKE_TIMEOUT_MS),
                    },
                };
                let outcome = core.invoke(request, Some(parent)).await;
                (action_id, invocation_id, outcome)
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = set.join_next().await {
            // 任务 panic 已由 `InvocationCore::invoke` 转成 Internal 错误，
            // 这里只防 join 失败（例如任务被 abort）。
            let Ok((action_id, invocation_id, outcome)) = joined else {
                continue;
            };
            out.extend(execution_route_items(action_id, invocation_id, outcome));
        }
        out
    }

    /// 开始一个新的搜索代次，返回该代次的父取消令牌。
    ///
    /// 若槽里存的是**别的**代次，先 `cancel()` 旧令牌再替换；
    /// 同代次重复调用则复用原令牌。
    fn begin_search_generation(&self, generation: QueryGeneration) -> CancellationToken {
        let mut slot = self.search_cancel.lock().unwrap();
        if let Some((current, token)) = slot.as_ref() {
            if *current == generation {
                return token.clone();
            }
            token.cancel();
        }
        let token = CancellationToken::new();
        *slot = Some((generation, token.clone()));
        token
    }

    /// 调用一个动作。
    ///
    /// 委托给 [`InvocationCore::invoke`]；若动作请求打开 Surface，
    /// 则复用 [`Self::open_surface`] 完成渲染与会话创建，返回 [`InvokeOutcome::SurfaceOpened`]。
    pub async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        let action_id = request.action_id.clone();
        let outcome = self.core().invoke(request, None).await;
        if let ActionOutcome::OpenSurface { surface_id, params } = outcome {
            let plugin_id = {
                let reg = self.registry.read().await;
                reg.plugin_id_for_action(&action_id).map(str::to_string)
            };
            let Some(plugin_id) = plugin_id else {
                return flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(
                    ActionError::UnknownSurface {
                        plugin_id: String::new(),
                        surface_id,
                    },
                ));
            };
            return match self.open_surface(&plugin_id, &surface_id, &params).await {
                Ok(open) => flick_domain::InvokeOutcome::SurfaceOpened(open),
                Err(_) => flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(
                    ActionError::UnknownSurface {
                        plugin_id,
                        surface_id,
                    },
                )),
            };
        }
        flick_domain::InvokeOutcome::Completed(outcome)
    }

    /// 解析并执行一次能力调用。
    ///
    /// 门禁顺序：已用深度 → 能力存在 → 调用方已声明依赖 → 主版本兼容 →
    /// `plugin_callable` → 提供方可用（未被依赖解析移除）→ 超时执行。
    /// 执行上下文以**提供方**身份构造，因此提供方读到的是自己的设置与数据；
    /// 提供方再调用第三方能力时，按提供方自己声明的依赖继续门禁。插件侧
    /// 请改用 [`PluginContext::capability_invoker`]，那里的调用方身份由宿主
    /// 绑定，插件无法伪造。
    pub async fn resolve_capability(
        &self,
        caller_plugin_id: &str,
        request: &flick_domain::CapabilityRequest,
    ) -> Result<flick_domain::CapabilityResponse, flick_domain::CapabilityError> {
        self.capability_kernel()
            .resolve(caller_plugin_id, request, 0)
            .await
    }

    /// 直接打开一个 Surface（顶层打开，不记录来源）。
    ///
    /// 必须携带目标 Surface 所属插件 id，宿主按 `(plugin_id, surface_id)` 精确解析；
    /// 不再支持按全局唯一 `surface_id` 模糊扫描。
    pub async fn open_surface(
        &self,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<flick_domain::SurfaceOpen, String> {
        self.open_surface_from(None, plugin_id, surface_id, params)
            .await
    }

    /// 从指定来源 Surface 打开另一个 Surface，并把来源写入会话与返回值。
    ///
    /// `origin` 是来源会话 id；来源已不存在时按顶层打开处理（来源字段为 `None`）。
    pub async fn open_surface_from(
        &self,
        origin: Option<SurfaceSessionId>,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<flick_domain::SurfaceOpen, String> {
        let (from_plugin_id, from_surface_id) = match origin {
            Some(origin_session) => {
                let sessions = self.surface_sessions.read().await;
                match sessions.get(&origin_session) {
                    Some(state) => (
                        Some(state.session.plugin_id.clone()),
                        Some(state.session.surface_id.clone()),
                    ),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        let (
            plugin_id,
            needs_search,
            search_placeholder,
            geometry,
            footer,
            surface_title,
            plugin_icon,
            rendered_by_plugin,
        ) = {
            let reg = self.registry.read().await;
            let plugin_id = plugin_id.to_string();
            // Surface 的展示信息（名称、图标）取自所属插件。
            let display_id = plugin_id.clone();
            let manifest = reg.manifest(&display_id);
            // search 标记来自宿主注册的原生 Surface 元数据。
            let meta = self.native_surface_meta(&plugin_id, surface_id);
            let needs_search = meta.as_ref().map(|m| m.needs_search).unwrap_or(false);
            let search_placeholder = meta
                .as_ref()
                .and_then(|m| m.search_placeholder.clone());
            // 窗口几何由插件在注册原生 Surface 时声明，随元数据一路带到外壳。
            let geometry = meta.as_ref().and_then(|m| m.geometry);
            // 是否带底栏同样在注册时声明，运行期不可切换。
            let footer = meta.as_ref().is_some_and(|m| m.footer);
            let surface_title = meta.and_then(|m| Option::from(m.title.clone()));
            let plugin_icon = manifest.and_then(|m| m.icon.clone());
            // 谁画这扇窗：进程内插件由宿主建视图，进程外插件在自己的进程里开窗。
            let rendered_by_plugin = manifest
                .is_some_and(|m| m.kind.renders_in_plugin_process());
            (
                plugin_id,
                needs_search,
                search_placeholder,
                geometry,
                footer,
                surface_title,
                plugin_icon,
                rendered_by_plugin,
            )
        };
        let session_id = SurfaceSessionId::new();
        let mut effective_params = params.clone();
        if let Some(title) = surface_title {
            effective_params.insert(flick_domain::SURFACE_TITLE_PARAM.to_string(), title);
        }
        if let Some(icon) = plugin_icon {
            effective_params.insert(flick_domain::PLUGIN_ICON_PARAM.to_string(), icon);
        }
        let session = SurfaceSession {
            id: session_id,
            plugin_id: plugin_id.clone(),
            surface_id: surface_id.to_string(),
            params: effective_params.clone(),
            from_plugin_id: from_plugin_id.clone(),
            from_surface_id: from_surface_id.clone(),
        };
        self.surface_sessions
            .write()
            .await
            .insert(session_id, SurfaceSessionState { session });
        Ok(flick_domain::SurfaceOpen {
            surface_id: surface_id.to_string(),
            session_id,
            needs_search,
            plugin_id: Some(plugin_id),
            params: effective_params,
            from_plugin_id,
            from_surface_id,
            search_placeholder,
            geometry,
            footer,
            rendered_by_plugin,
        })
    }

    /// 关闭一个 Surface 会话（幂等）：仅移除会话记录。
    /// 原生视图的生命周期由外壳负责（视图销毁即释放资源）。
    pub async fn surface_closed(&self, session_id: SurfaceSessionId) {
        let mut sessions = self.surface_sessions.write().await;
        sessions.remove(&session_id);
    }

    /// 取消正在执行中的调用。
    ///
    /// 如果找到了该调用且其取消令牌是首次收到信号
    /// （即此前尚未取消），则返回 `true`。
    pub async fn cancel(&self, invocation_id: InvocationId) -> bool {
        let active = self.active.lock().await;
        match active.get(&invocation_id) {
            Some(entry) => {
                if entry.cancel_token.is_cancelled() {
                    false
                } else {
                    entry.cancel_token.cancel();
                    true
                }
            }
            None => false,
        }
    }
}

impl InvocationCore {
    /// 把自身字段拼成能力解析快照，供上下文构造与能力调用使用。
    fn kernel(&self) -> CapabilityKernel {
        CapabilityKernel {
            registry: Arc::clone(&self.registry),
            settings: Arc::clone(&self.settings),
            secrets: Arc::clone(&self.secrets),
            paths: Arc::clone(&self.paths),
            theme: self.theme,
            plugin_data: self.plugin_data.clone(),
            platform: self.platform.clone(),
        }
    }
    /// 调用一个动作。
    ///
    /// 1. 在注册表中查找处理器（读锁，立即释放）。
    /// 2. 使用取消令牌（`parent_token` 存在时取其子令牌）生成处理器任务。
    /// 3. 将处理器的完成与请求截止时间、外部取消进行竞速。
    /// 4. 完成后清理活动条目。
    async fn invoke(
        &self,
        mut request: ActionRequest,
        parent_token: Option<CancellationToken>,
    ) -> ActionOutcome {
        let invocation_id = request.invocation_id;
        let deadline = request.deadline.timeout;

        // 调用入口做一次显式输入归一化（搜索阶段不做 I/O）。
        if request.source != flick_domain::ActionSource::SearchRoute {
            normalize_path_input(&mut request.input);
        }

        // ── 1. 查找处理器（仅短暂持有读锁） ────────
        let (handler, accepts_no_input, plugin_id, concurrency): (
            Arc<dyn ActionHandler>,
            bool,
            String,
            ConcurrencyPolicy,
        ) = {
            let reg = self.registry.read().await;
            match reg.find_by_id(&request.action_id) {
                Some((desc, h)) => {
                    // 语义：`input_matchers` 为空表示该动作不接受任何输入。
                    // 搜索框里的文本只用于路由，不应作为插件输入传入；这里统一归一化为空输入。
                    let no_input = desc.input_matchers.is_empty();
                    let Some(plugin_id) = reg.plugin_id_for_action(&request.action_id) else {
                        return ActionOutcome::Error(ActionError::UnknownAction {
                            action_id: request.action_id.to_string(),
                        });
                    };
                    (
                        Arc::clone(h),
                        no_input,
                        plugin_id.to_string(),
                        desc.concurrency,
                    )
                }
                None => {
                    return ActionOutcome::Error(ActionError::UnknownAction {
                        action_id: request.action_id.to_string(),
                    });
                }
            }
        };
        // 注册表的读锁在此处释放
        if accepts_no_input && request.input.kind != InputType::None {
            // 只清掉搜索框文本；`fields` 是动作 schema 声明的参数
            // （CLI 的 `--param`），与输入类型无关，必须保留。
            let fields = std::mem::take(&mut request.input.fields);
            request.input = ActionInput::none().with_fields(fields);
        }

        // ── 2. 准备取消令牌并生成任务 ───────────────────
        // 有父令牌时用子令牌，父令牌取消会级联到本次调用。
        let token = match parent_token {
            Some(parent) => parent.child_token(),
            None => CancellationToken::new(),
        };
        // 上下文经 `CapabilityKernel` 构造：除设置/secret/目录/主题/数据外，
        // 还注入绑定到本插件的能力调用器（深度从 0 开始）。
        let ctx = self.kernel().context_for(token.clone(), &plugin_id, 0);

        // 存入活动映射，以便 `cancel()` 能找到它。
        // 用守卫托管清理：即使本 future 中途被丢弃，也会移除条目。
        let _active_guard = ActiveGuard {
            active: Arc::clone(&self.active),
            invocation_id,
        };
        {
            let mut active = self.active.lock().await;
            // 独占动作的门禁：检查与占位必须在同一把锁内完成，否则两个并发
            // 调用会同时通过检查。搜索阶段的批量调用豁免，其并发由
            // `SEARCH_INVOKE_TIMEOUT_MS` 与 `MAX_EXECUTION_ITEMS_PER_ACTION` 控制。
            //
            // 拒绝时 `_active_guard` 已在上面构造，`return` 会触发它执行一次
            // `Drop`；此时本 `invocation_id` 从未插入，`remove` 是空操作，
            // 不会误删他人的条目。
            if concurrency == ConcurrencyPolicy::Exclusive
                && request.source != flick_domain::ActionSource::SearchRoute
                && active
                    .values()
                    .any(|entry| entry.action_id == request.action_id)
            {
                return ActionOutcome::Error(ActionError::Busy {
                    action_id: request.action_id.to_string(),
                });
            }
            active.insert(
                invocation_id,
                ActiveEntry {
                    cancel_token: token.clone(),
                    action_id: request.action_id.clone(),
                },
            );
        }

        // 生成处理器任务。
        let req_for_task = request.clone();
        let join_handle = tokio::spawn(async move { handler.invoke(req_for_task, ctx).await });

        // ── 3. 竞速：处理器完成 vs 截止时间 vs 外部取消
        let outcome = tokio::select! {
            // 分支 A — 处理器自然完成
            result = join_handle => {
                match result {
                    Ok(inner) => inner.unwrap_or_else(ActionOutcome::Error),
                    Err(join_err) => {
                        tracing::error!(invocation_id = %invocation_id, "handler panicked: {join_err}");
                        ActionOutcome::Error(ActionError::Internal {
                            message: "handler task panicked".into(),
                        })
                    }
                }
            }
            // 分支 B — 超过截止时间
            _ = tokio::time::sleep(deadline) => {
                token.cancel();
                ActionOutcome::Error(ActionError::DeadlineExceeded)
            }
            // 分支 C — 外部取消（有人调用了 `cancel()` 或父令牌被取消）
            _ = token.cancelled() => {
                ActionOutcome::Error(ActionError::Cancelled)
            }
        };

        // ── 4. 清理 ────────────────────────────────────────────
        // 由 `_active_guard` 的 `Drop` 负责移除（正常返回与 future 丢弃两条路径统一）。

        outcome
    }
}

impl ActionRuntime {
    /// 派发命中的动态 Provider（按触发词过滤，如网页搜索）。
    ///
    /// 插件本身不再是搜索结果：插件页 Surface 已删除，插件清单改由主页的
    /// 「我的插件」页展示，单个插件的贡献仍可经
    /// [`ActionRuntime::catalog_snapshot`] 读到。
    pub async fn search_providers(
        &self,
        context: &InputContext,
    ) -> Vec<flick_domain::SearchResult> {
        // 空输入直接短路：任何 Provider 都不为空查询服务（入口行由动作搜索
        // 提供），这里不 wake 它们，避免白付一次 150ms 预算。
        if context.raw_text.trim().is_empty() {
            return Vec::new();
        }
        // 四个安全点：①并发（总耗时约等于最慢那个）；②每个任务 150ms 硬超时；
        // ③单任务 panic/超时只让自己缺席（`join_next` 的 `Err` 被跳过）；
        // ④结果按 `descriptor.max_results` 截断，数量不受插件控制。
        let mut providers = self.registry.read().await.providers_for_query(context);
        // 按用户启用开关过滤：禁用的 Provider 不 spawn、也不再读设置快照。
        let mut enabled: Vec<(ProviderHandle, ConfigSnapshot)> = Vec::new();
        for handle in providers.drain(..) {
            let settings = self.snapshot_for(&handle.owner);
            let desc = handle.provider.descriptor();
            if provider_enabled(&settings, desc) {
                enabled.push((handle, settings));
            }
        }
        let mut providers = enabled;
        // 展示顺序：聚合（Grid）在前、列表（List）在后；同模式按 Provider id 升序。
        providers.sort_by(|a, b| {
            let a = a.0.provider.descriptor();
            let b = b.0.provider.descriptor();
            let rank_a = u8::from(!matches!(
                a.result_view,
                flick_domain::SearchResultView::Grid
            ));
            let rank_b = u8::from(!matches!(
                b.result_view,
                flick_domain::SearchResultView::Grid
            ));
            rank_a.cmp(&rank_b).then_with(|| a.id.cmp(&b.id))
        });
        let mut rows: Vec<flick_domain::SearchResult> = Vec::new();
        if !providers.is_empty() {
            let mut set = tokio::task::JoinSet::new();
            for (order, (handle, settings)) in providers.into_iter().enumerate() {
                let context = context.clone();
                let descriptor = handle.provider.descriptor().clone();
                let limit = descriptor.max_results;
                let provider = handle.provider;
                let source = flick_domain::SearchSource {
                    provider_id: descriptor.id.clone(),
                    title: descriptor.title.clone(),
                    view: descriptor.result_view,
                };
                set.spawn(async move {
                    match tokio::time::timeout(
                        std::time::Duration::from_millis(SEARCH_PROVIDER_TIMEOUT_MS),
                        provider.search(&context, &settings),
                    )
                    .await
                    {
                        Ok(mut rows) => {
                            rows.truncate(limit);
                            for row in &mut rows {
                                row.source = Some(source.clone());
                            }
                            (order, rows)
                        }
                        Err(_) => {
                            tracing::warn!(
                                provider = %source.provider_id,
                                "provider search timed out"
                            );
                            (order, Vec::new())
                        }
                    }
                });
            }
            let mut collected: Vec<(usize, Vec<flick_domain::SearchResult>)> = Vec::new();
            while let Some(joined) = set.join_next().await {
                if let Ok(pair) = joined {
                    collected.push(pair);
                }
            }
            collected.sort_by_key(|(order, _)| *order);
            for (_, mut batch) in collected {
                rows.append(&mut batch);
            }
        }
        rows
    }
}

/// 该 provider 是否被用户启用：读 `provider_enabled_{id}`，缺省用 descriptor 默认值。
pub(crate) fn provider_enabled(
    settings: &ConfigSnapshot,
    desc: &SearchProviderDescriptor,
) -> bool {
    settings
        .bool(&crate::registry::provider_enabled_key(&desc.id))
        .unwrap_or(desc.enabled_by_default)
}

impl Default for ActionRuntime {
    /// 单测与 demo 用的便捷构造：注入中性的 Fake 能力。
    fn default() -> Self {
        Self::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        )
    }
}

/// 将一次 `search_invocable` Action 的结果归一化为 [`RouteItem`] 执行项。
///
/// 数组结果逐项展开，单项结果作为单条执行项；`Error`/`OpenSurface`
/// 不产生执行项（仅记录日志）。标题按 `title`/`name`/`label` 回退。
/// 结果按 [`MAX_EXECUTION_ITEMS_PER_ACTION`] 截断。
///
/// 分数统一为 `0.0`：Runtime 没有父 Action 的分数，由 Presenter 合并时继承。
fn execution_route_items(
    parent_action_id: ActionId,
    invocation_id: InvocationId,
    outcome: ActionOutcome,
) -> Vec<RouteItem> {
    let mut items = Vec::new();
    let mut push = |raw: serde_json::Value, fallback_title: String, index: usize| {
        let object = raw.as_object();
        let item_id = object
            .and_then(|o| o.get("id"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{parent_action_id}:index:{index}"));
        let title = object
            .and_then(|o| {
                o.get("title")
                    .or_else(|| o.get("name"))
                    .or_else(|| o.get("label"))
            })
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or(fallback_title);
        let subtitle = object
            .and_then(|o| o.get("subtitle").or_else(|| o.get("description")))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let icon = object
            .and_then(|o| o.get("icon"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let badge = object
            .and_then(|o| o.get("badge"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let item = flick_domain::ExecutionItem {
            item_id,
            parent_action_id: parent_action_id.clone(),
            invocation_id,
            title,
            subtitle,
            icon,
            badge,
            output: raw,
        };
        items.push(RouteItem::execution(item, 0.0));
    };
    match outcome {
        ActionOutcome::Data(serde_json::Value::Array(values)) => {
            for (i, value) in values.into_iter().enumerate() {
                push(value, format!("结果 {}", i + 1), i);
            }
        }
        ActionOutcome::Data(value) => push(value.clone(), value.to_string(), 0),
        ActionOutcome::Text(text) => push(serde_json::Value::String(text.clone()), text, 0),
        // 通知改由宿主发系统通知，不再在搜索结果里占一行。
        ActionOutcome::Notice { .. } => {}
        ActionOutcome::Url(url) => push(serde_json::Value::String(url.clone()), url, 0),
        ActionOutcome::File(file) => push(
            serde_json::to_value(file).unwrap_or_default(),
            "文件".into(),
            0,
        ),
        ActionOutcome::Error(error) => {
            tracing::warn!(?error, "search_invoke error dropped");
        }
        ActionOutcome::OpenSurface { .. } => {
            tracing::warn!("search_invoke returned OpenSurface; dropped");
        }
        ActionOutcome::NeedsInput { .. } => {
            tracing::warn!("search_invoke returned NeedsInput; dropped");
        }
    }
    // 单个 Action 最多展开 20 条执行项，避免插件返回大列表时撑爆候选面板。
    items.truncate(MAX_EXECUTION_ITEMS_PER_ACTION);
    items
}

#[cfg(test)]
mod active_guard_tests {
    //! 校验 [`ActiveGuard`] 在 future 被丢弃时仍会清理 `active` 表。

    use super::*;
    use flick_domain::*;
    use flick_plugin::ActionSpec;
    use std::time::Duration;

    /// 永不自主完成的处理器，用于模拟「调用尚未结束」。
    struct HangingHandler;

    #[async_trait::async_trait]
    impl ActionHandler for HangingHandler {
        async fn invoke(
            &self,
            _request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<ActionOutcome, ActionError> {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(ActionOutcome::Text("late".into()))
        }
    }

    /// 持有一个挂起 Action 的插件。
    struct HangingPlugin;

    impl Plugin for HangingPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "flick.test.hang".into(),
                name: "Hang".into(),
                author: "Flick".into(),
                version: "1.0.0".into(),
                kind: PluginKind::BuiltInRust,
                keywords: vec![],
                icon: None,
                profile: PluginProfile::default(),
                permissions: vec![],
                plugin_dependencies: vec![],
                settings: vec![],
                supported_os: vec![],
                supported_architectures: vec![],

                capabilities: vec![],
                capability_dependencies: vec![],
                startup: flick_domain::PluginStartup::default(),
                actions: Vec::new(),
            }
        }

        fn actions(&self) -> Vec<ActionSpec> {
            let mut descriptor = ActionDescriptor::new(
                ActionId::from_static("flick.test.hang.v1.hang"),
                "挂起",
                vec!["挂起".into()],
                ConcurrencyPolicy::Parallel,
            );
            descriptor.input_matchers = Vec::new();
            vec![ActionSpec {
                remote: false,
                descriptor,
                handler: Arc::new(HangingHandler),
            }]
        }
    }

    /// future 被丢弃时，`active` 表中的条目必须被移除（不泄漏取消令牌）。
    #[tokio::test]
    async fn dropped_invoke_removes_active_entry() {
        let runtime = ActionRuntime::default();
        runtime.register_plugin(&HangingPlugin).await.unwrap();

        let request = ActionRequest {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static("flick.test.hang.v1.hang"),
            input: ActionInput::none(),
            source: ActionSource::Ui,
            deadline: Deadline::from_secs(30),
        };

        // 50ms 后放弃等待：模拟上层 select!/JoinSet abort 丢弃 future。
        let result = tokio::time::timeout(Duration::from_millis(50), runtime.invoke(request)).await;
        assert!(
            result.is_err(),
            "invoke should still be running when dropped"
        );

        assert!(
            runtime.active.lock().await.is_empty(),
            "dropped invoke must not leak its active entry"
        );
    }
}

#[cfg(test)]
mod path_input_tests {
    //! 校验调用入口的 `PathCandidate -> File` 归一化。

    use super::*;
    use flick_domain::*;
    use flick_plugin::ActionSpec;
    use std::sync::Mutex;

    /// 记录最后一次调用收到的输入类型。
    #[derive(Clone, Default)]
    struct Seen(Arc<Mutex<Option<InputType>>>);

    struct CapturingHandler {
        seen: Seen,
    }

    #[async_trait::async_trait]
    impl ActionHandler for CapturingHandler {
        async fn invoke(
            &self,
            request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<ActionOutcome, ActionError> {
            *self.seen.0.lock().unwrap() = Some(request.input.kind);
            Ok(ActionOutcome::Text("ok".into()))
        }
    }

    struct CapturePlugin {
        seen: Seen,
    }

    impl Plugin for CapturePlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "flick.test.path".into(),
                name: "Path".into(),
                author: "Flick".into(),
                version: "1.0.0".into(),
                kind: PluginKind::BuiltInRust,
                keywords: vec![],
                icon: None,
                profile: PluginProfile::default(),
                permissions: vec![],
                plugin_dependencies: vec![],
                settings: vec![],
                supported_os: vec![],
                supported_architectures: vec![],

                capabilities: vec![],
                capability_dependencies: vec![],
                startup: flick_domain::PluginStartup::default(),
                actions: Vec::new(),
            }
        }

        fn actions(&self) -> Vec<ActionSpec> {
            let mut descriptor = ActionDescriptor::new(
                ActionId::from_static("flick.test.path.v1.open"),
                "打开路径",
                vec!["打开路径".into()],
                ConcurrencyPolicy::Parallel,
            );
            descriptor.input_matchers = vec![
                flick_domain::InputMatcher::Files {
                    label: "打开路径".into(),
                    file_type: None,
                    extensions: vec![],
                    match_pattern: None,
                    min_length: None,
                    max_length: None,
                },
            ];
            vec![ActionSpec {
                remote: false,
                descriptor,
                handler: Arc::new(CapturingHandler {
                    seen: self.seen.clone(),
                }),
            }]
        }
    }

    fn path_request(uri: Option<String>) -> ActionRequest {
        ActionRequest {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static("flick.test.path.v1.open"),
            input: ActionInput {
                kind: InputType::PathCandidate,
                text: uri.clone().unwrap_or_default(),
                image: None,
                files: uri
                    .map(|uri| {
                        vec![FileInput {
                            uri,
                            display_name: "x".into(),
                            extension: None,
                            is_dir: false,
                            mime: None,
                        }]
                    })
                    .unwrap_or_default(),
                fields: std::collections::BTreeMap::new(),
            },
            source: ActionSource::Ui,
            deadline: Deadline::from_secs(5),
        }
    }

    #[test]
    fn uri_to_path_strips_prefix_and_decodes() {
        assert_eq!(
            uri_to_path("file:///tmp/a%20b.txt"),
            Some(std::path::PathBuf::from("/tmp/a b.txt"))
        );
        assert_eq!(
            uri_to_path("file://localhost/tmp/x"),
            Some(std::path::PathBuf::from("/tmp/x"))
        );
        assert_eq!(uri_to_path("/tmp/plain"), None);
        assert_eq!(uri_to_path("file://"), None);
    }

    #[tokio::test]
    async fn existing_path_is_upgraded_to_file() {
        let seen = Seen::default();
        let runtime = ActionRuntime::default();
        runtime
            .register_plugin(&CapturePlugin { seen: seen.clone() })
            .await
            .unwrap();

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("flick_norm_{unique}.txt"));
        std::fs::write(&path, b"x").unwrap();

        let uri = format!("file://{}", path.display());
        let _ = runtime.invoke(path_request(Some(uri))).await;

        assert_eq!(
            *seen.0.lock().unwrap(),
            Some(InputType::File),
            "存在的路径应升级为 InputType::File"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn missing_path_stays_path_candidate() {
        let seen = Seen::default();
        let runtime = ActionRuntime::default();
        runtime
            .register_plugin(&CapturePlugin { seen: seen.clone() })
            .await
            .unwrap();

        let _ = runtime
            .invoke(path_request(Some(
                "file:///tmp/flick-definitely-missing-file".into(),
            )))
            .await;

        assert_eq!(
            *seen.0.lock().unwrap(),
            Some(InputType::PathCandidate),
            "不存在的路径保持 PathCandidate"
        );
    }
}

#[cfg(test)]
mod concurrency_tests {
    //! 校验 [`ConcurrencyPolicy::Exclusive`] 的并发门禁。

    use super::*;
    use flick_domain::*;
    use flick_plugin::ActionSpec;
    use std::time::Duration;

    /// 慢处理器：睡 100ms 后返回，用于让首个调用短暂占住门禁。
    struct SlowHandler;

    #[async_trait::async_trait]
    impl ActionHandler for SlowHandler {
        async fn invoke(
            &self,
            _request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<ActionOutcome, ActionError> {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(ActionOutcome::Text("slow".into()))
        }
    }

    /// 立刻返回的处理器，并累计调用次数。
    struct QuickHandler(Arc<std::sync::Mutex<usize>>);

    #[async_trait::async_trait]
    impl ActionHandler for QuickHandler {
        async fn invoke(
            &self,
            _request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<ActionOutcome, ActionError> {
            *self.0.lock().unwrap() += 1;
            Ok(ActionOutcome::Text("quick".into()))
        }
    }

    /// 按指定并发策略注册单个动作的插件。
    struct PolicyPlugin {
        /// 插件 id（必须与动作命名空间一致）。
        id: &'static str,
        /// 动作 id。
        action_id: &'static str,
        /// 该动作的并发策略。
        concurrency: ConcurrencyPolicy,
        /// 该动作的处理器。
        handler: Arc<dyn ActionHandler>,
    }

    impl Plugin for PolicyPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: self.id.into(),
                name: "Policy".into(),
                author: "Flick".into(),
                version: "1.0.0".into(),
                kind: PluginKind::BuiltInRust,
                keywords: vec![],
                icon: None,
                profile: PluginProfile::default(),
                permissions: vec![],
                plugin_dependencies: vec![],
                settings: vec![],
                supported_os: vec![],
                supported_architectures: vec![],
                capabilities: vec![],
                capability_dependencies: vec![],
                startup: flick_domain::PluginStartup::default(),
                actions: Vec::new(),
            }
        }

        fn actions(&self) -> Vec<ActionSpec> {
            let mut descriptor = ActionDescriptor::new(
                ActionId::from_static(self.action_id),
                "策略动作",
                vec!["策略动作".into()],
                self.concurrency,
            );
            descriptor.input_matchers = Vec::new();
            vec![ActionSpec {
                remote: false,
                descriptor,
                handler: Arc::clone(&self.handler),
            }]
        }
    }

    /// 记录收到的输入，用来验证归一化不会丢掉 schema 字段。
    struct RecordingHandler {
        seen: Arc<std::sync::Mutex<Vec<ActionInput>>>,
    }

    #[async_trait::async_trait]
    impl ActionHandler for RecordingHandler {
        async fn invoke(
            &self,
            request: ActionRequest,
            _ctx: PluginContext,
        ) -> Result<ActionOutcome, ActionError> {
            self.seen.lock().unwrap().push(request.input.clone());
            Ok(ActionOutcome::Notice {
                message: "recorded".into(),
            })
        }
    }

    /// `supported_inputs == [None]` 的动作会丢掉搜索框文本，
    /// 但 `--param` 传进来的 schema 字段必须保留。
    #[tokio::test]
    async fn no_input_normalization_keeps_schema_fields() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let plugin = PolicyPlugin {
            id: "flick.test.noinput",
            action_id: "flick.test.noinput.v1.run",
            concurrency: ConcurrencyPolicy::Parallel,
            handler: Arc::new(RecordingHandler {
                seen: Arc::clone(&seen),
            }),
        };
        let runtime = ActionRuntime::default();
        runtime.register_plugin(&plugin).await.unwrap();

        let mut request = request("flick.test.noinput.v1.run", ActionSource::Cli);
        request.input = ActionInput::plain_text("ignored").with_fields(
            [("city".to_string(), "上海".to_string())]
                .into_iter()
                .collect(),
        );
        runtime.invoke(request).await;

        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, InputType::None);
        assert!(recorded[0].text.is_empty());
        assert_eq!(recorded[0].field("city"), Some("上海"));
    }

    /// 构造一个指向给定动作的调用请求。
    fn request(action_id: &'static str, source: ActionSource) -> ActionRequest {
        ActionRequest {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static(action_id),
            input: ActionInput::none(),
            source,
            deadline: Deadline::from_secs(30),
        }
    }

    /// 断言结果为 `Completed` 并取出内部 `ActionOutcome`。
    fn completed(outcome: InvokeOutcome) -> ActionOutcome {
        match outcome {
            InvokeOutcome::Completed(outcome) => outcome,
            other => panic!("expected Completed, got {other:?}"),
        }
    }

    /// 轮询等待首个调用真正进入 `active` 表，避免依赖固定睡眠时长。
    ///
    /// 固定 `sleep` 在慢机器上会让「首个调用还没开始」被误判成「门禁没生效」，
    /// 在快机器上则白等。轮询把等待收敛到「状态确实到位」这一刻。
    async fn wait_until_active(runtime: &ActionRuntime) {
        for _ in 0..200 {
            if !runtime.active.lock().await.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("首个调用未在预期时间内进入 active 表");
    }

    /// `Exclusive` 动作在首次调用未结束时，第二个调用必须被立即拒绝。
    #[tokio::test]
    async fn exclusive_action_rejects_concurrent_invocation() {
        let runtime = Arc::new(ActionRuntime::default());
        runtime
            .register_plugin(&PolicyPlugin {
                id: "flick.test.exclusive",
                action_id: "flick.test.exclusive.v1.run",
                concurrency: ConcurrencyPolicy::Exclusive,
                handler: Arc::new(SlowHandler),
            })
            .await
            .unwrap();

        let first = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move {
                runtime
                    .invoke(request("flick.test.exclusive.v1.run", ActionSource::Ui))
                    .await
            }
        });

        wait_until_active(&runtime).await;

        let second = completed(
            runtime
                .invoke(request("flick.test.exclusive.v1.run", ActionSource::Ui))
                .await,
        );

        assert!(
            matches!(second, ActionOutcome::Error(ActionError::Busy { .. })),
            "第二个调用应被拒绝，实际: {second:?}"
        );

        let first = completed(first.await.unwrap());
        assert!(
            matches!(first, ActionOutcome::Text(ref text) if text == "slow"),
            "首个调用应正常完成，实际: {first:?}"
        );
    }

    /// 默认 `Parallel` 动作不受门禁影响。
    #[tokio::test]
    async fn parallel_action_allows_concurrent_invocations() {
        let runtime = Arc::new(ActionRuntime::default());
        runtime
            .register_plugin(&PolicyPlugin {
                id: "flick.test.parallel",
                action_id: "flick.test.parallel.v1.run",
                concurrency: ConcurrencyPolicy::Parallel,
                handler: Arc::new(SlowHandler),
            })
            .await
            .unwrap();

        let first = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move {
                runtime
                    .invoke(request("flick.test.parallel.v1.run", ActionSource::Ui))
                    .await
            }
        });

        wait_until_active(&runtime).await;

        let second = completed(
            runtime
                .invoke(request("flick.test.parallel.v1.run", ActionSource::Ui))
                .await,
        );

        assert!(
            !matches!(second, ActionOutcome::Error(ActionError::Busy { .. })),
            "并行动作不应被拒绝，实际: {second:?}"
        );

        first.await.unwrap();
    }

    /// 首次调用结束后，`Exclusive` 动作允许下一次调用。
    #[tokio::test]
    async fn exclusive_action_allows_sequential_invocations() {
        let hits = Arc::new(std::sync::Mutex::new(0usize));
        let runtime = ActionRuntime::default();
        runtime
            .register_plugin(&PolicyPlugin {
                id: "flick.test.sequential",
                action_id: "flick.test.sequential.v1.run",
                concurrency: ConcurrencyPolicy::Exclusive,
                handler: Arc::new(QuickHandler(Arc::clone(&hits))),
            })
            .await
            .unwrap();

        for _ in 0..2 {
            let outcome = completed(
                runtime
                    .invoke(request("flick.test.sequential.v1.run", ActionSource::Ui))
                    .await,
            );
            assert!(
                !matches!(outcome, ActionOutcome::Error(ActionError::Busy { .. })),
                "顺序调用不应被拒绝，实际: {outcome:?}"
            );
        }

        assert_eq!(*hits.lock().unwrap(), 2, "两次调用都应真正执行");
    }

    /// 搜索阶段的批量调用豁免门禁。
    #[tokio::test]
    async fn exclusive_gate_skips_search_route() {
        let runtime = Arc::new(ActionRuntime::default());
        runtime
            .register_plugin(&PolicyPlugin {
                id: "flick.test.searchgate",
                action_id: "flick.test.searchgate.v1.run",
                concurrency: ConcurrencyPolicy::Exclusive,
                handler: Arc::new(SlowHandler),
            })
            .await
            .unwrap();

        let first = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move {
                runtime
                    .invoke(request("flick.test.searchgate.v1.run", ActionSource::Ui))
                    .await
            }
        });

        wait_until_active(&runtime).await;

        let search = completed(
            runtime
                .invoke(request(
                    "flick.test.searchgate.v1.run",
                    ActionSource::SearchRoute,
                ))
                .await,
        );

        assert!(
            !matches!(search, ActionOutcome::Error(ActionError::Busy { .. })),
            "搜索阶段不应被门禁拦截，实际: {search:?}"
        );

        first.await.unwrap();
    }

    /// 被拒绝的调用不能污染 `active` 表。
    #[tokio::test]
    async fn busy_rejection_does_not_leak_active_entry() {
        let runtime = Arc::new(ActionRuntime::default());
        runtime
            .register_plugin(&PolicyPlugin {
                id: "flick.test.noleak",
                action_id: "flick.test.noleak.v1.run",
                concurrency: ConcurrencyPolicy::Exclusive,
                handler: Arc::new(SlowHandler),
            })
            .await
            .unwrap();

        let first = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move {
                runtime
                    .invoke(request("flick.test.noleak.v1.run", ActionSource::Ui))
                    .await
            }
        });

        wait_until_active(&runtime).await;

        let second = completed(
            runtime
                .invoke(request("flick.test.noleak.v1.run", ActionSource::Ui))
                .await,
        );
        assert!(
            matches!(second, ActionOutcome::Error(ActionError::Busy { .. })),
            "第二个调用应被拒绝，实际: {second:?}"
        );

        first.await.unwrap();

        // 清理可能由后台任务异步完成，轮询等待而不是假定立即为空。
        for _ in 0..50 {
            if runtime.active.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            runtime.active.lock().await.is_empty(),
            "所有调用结束后 active 表应为空"
        );
    }
}

#[cfg(test)]
mod plugin_data_store_tests {
    use super::*;
    use flick_domain::plugin_data::{PluginDataError, PluginDataStore};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemoryPluginDataStore {
        values: Mutex<HashMap<(String, String), Value>>,
    }

    impl PluginDataStore for MemoryPluginDataStore {
        fn get(&self, plugin_id: &str, key: &str) -> Result<Option<Value>, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .get(&(plugin_id.to_string(), key.to_string()))
                .cloned())
        }

        fn set(&self, plugin_id: &str, key: &str, value: &Value) -> Result<(), PluginDataError> {
            self.values
                .lock()
                .unwrap()
                .insert((plugin_id.to_string(), key.to_string()), value.clone());
            Ok(())
        }

        fn delete(&self, plugin_id: &str, key: &str) -> Result<bool, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .remove(&(plugin_id.to_string(), key.to_string()))
                .is_some())
        }

        fn list(
            &self,
            plugin_id: &str,
            prefix: &str,
        ) -> Result<Vec<(String, Value)>, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .iter()
                .filter(|((id, key), _)| id == plugin_id && key.starts_with(prefix))
                .map(|((_, key), value)| (key.clone(), value.clone()))
                .collect())
        }

        fn clear(&self, plugin_id: &str) -> Result<usize, PluginDataError> {
            let mut values = self.values.lock().unwrap();
            let before = values.len();
            values.retain(|(id, _), _| id != plugin_id);
            Ok(before - values.len())
        }
    }

    #[test]
    fn injected_plugin_data_store_is_readable() {
        let runtime = ActionRuntime::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        );
        let store = Arc::new(MemoryPluginDataStore::default());
        runtime.set_plugin_data_store(store);
        assert!(runtime.plugin_data_store().is_some(), "注入后应能读回存储");
    }
}

#[cfg(test)]
mod native_surface_meta_tests {
    use super::*;
    use flick_domain::PluginCatalog;
    use flick_plugin::ActionSpec;

    #[tokio::test]
    async fn native_surface_metadata_is_stored() {
        let runtime = ActionRuntime::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        );

        runtime.set_native_surface_metadata(vec![(
            "demo.plugin".into(),
            "demo.panel".into(),
            flick_domain::NativeSurfaceMeta {
                title: "Demo Panel".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                needs_search: true,
                search_placeholder: Some("输入关键词".into()),
                geometry: None,
                footer: false,
                settings_surface: false,
            },
        )]);

        let meta = runtime
            .native_surface_meta("demo.plugin", "demo.panel")
            .expect("metadata should be stored");
        assert_eq!(meta.title, "Demo Panel");
        assert!(meta.needs_search);
    }

    #[tokio::test]
    async fn settings_surface_flag_reaches_catalog_descriptor() {
        struct NoopHandler;

        #[async_trait::async_trait]
        impl flick_plugin::ActionHandler for NoopHandler {
            async fn invoke(
                &self,
                _request: flick_domain::ActionRequest,
                _ctx: flick_domain::PluginContext,
            ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
                Ok(flick_domain::ActionOutcome::Notice {
                    message: "noop".into(),
                })
            }
        }

        struct DemoPlugin;

        impl Plugin for DemoPlugin {
            fn manifest(&self) -> flick_domain::PluginManifest {
                flick_domain::PluginManifest {
                    id: "demo.plugin".into(),
                    name: "Demo".into(),
                    author: "test".into(),
                    version: "1.0.0".into(),
                    kind: flick_domain::PluginKind::BuiltInRust,
                    keywords: vec![],
                    icon: None,
                    profile: flick_domain::PluginProfile::default(),
                    permissions: vec![],
                    plugin_dependencies: vec![],
                    settings: vec![],
                    supported_os: vec![],
                    supported_architectures: vec![],
                    capabilities: vec![],
                    capability_dependencies: vec![],
                    startup: flick_domain::PluginStartup::default(),
                    actions: Vec::new(),
                }
            }

            fn actions(&self) -> Vec<ActionSpec> {
                vec![ActionSpec {
                    remote: false,
                    descriptor: flick_domain::ActionDescriptor::new(
                        flick_domain::ActionId::from_static("demo.plugin.run"),
                        "Run",
                        vec!["run".into()],
                        flick_domain::ConcurrencyPolicy::Parallel,
                    ),
                    handler: Arc::new(NoopHandler),
                }]
            }
        }

        let runtime = ActionRuntime::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        );
        runtime
            .register_plugin(&DemoPlugin)
            .await
            .expect("plugin registers");

        runtime.set_native_surface_metadata(vec![(
            "demo.plugin".into(),
            "demo.settings".into(),
            flick_domain::NativeSurfaceMeta {
                title: "设置".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                needs_search: false,
                search_placeholder: None,
                geometry: None,
                footer: false,
                settings_surface: true,
            },
        )]);

        let descriptor = runtime
            .catalog
            .read()
            .unwrap()
            .contributions("demo.plugin")
            .expect("plugin indexed")
            .surfaces
            .iter()
            .find(|surface| surface.id == "demo.settings")
            .expect("settings surface indexed")
            .clone();
        assert!(descriptor.settings_surface);
    }
}
