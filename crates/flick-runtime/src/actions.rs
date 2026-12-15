//! 动作调用 —— 宿主调用插件代码的执行侧。
//!
//! 这里集中动作调用的路径：动作调用（[`ActionInvoker::invoke`]）与搜索阶段
//! 调用（[`ActionInvoker::search_invoke`]）。调用的取消、并发门禁、截止时间与
//! 输入归一化也都在这一侧。
//!
//! 能力调用在 [`crate::capabilities`]、搜索 Provider 执行在
//! [`crate::search_providers`]、Surface 打开在 [`crate::surface`]——各侧互不
//! 引用（本侧只借用 [`crate::capabilities::CapabilityKernel`] 构造插件上下文），
//! 由 [`crate::ActionRuntime`] 契合：动作返回
//! [`ActionOutcome::OpenSurface`] 时由 runtime 转到 surface 侧。

use crate::capabilities::CapabilityKernel;
use crate::registry::ActionRegistry;
use crate::search_providers::SearchProviderRunner;
use flick_domain::settings::{ConfigSnapshot, SettingSecretReader};
use flick_domain::{
    ActionError, ActionId, ActionInput, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    InputContext, InputType, InvocationId, PluginContext, PluginPaths, PluginPlatform,
    QueryGeneration, RouteItem,
};
use flick_platform::{NoopNotifier, PluginPlatformFacade, UrlOpener};
use flick_plugin::{ActionHandler, SettingsProvider};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// 搜索阶段单个 Action 最多展开多少条执行项。
pub const MAX_EXECUTION_ITEMS_PER_ACTION: usize = 20;

/// 搜索阶段调用单个 Action 的截止时间（毫秒）。
///
/// 由宿主固定，插件不能通过 manifest 或 descriptor 延长。
pub const SEARCH_INVOKE_TIMEOUT_MS: u64 = 150;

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
    /// 与 [`InvocationCore::active`] 共享的活动调用表。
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

/// 动作调用引擎：持有在途调用表与搜索代次取消槽，负责动作调用与搜索阶段
/// 调用的执行路径。能力调用与搜索 Provider 执行已分别移居
/// [`crate::capabilities`] 与 [`crate::search_providers`]，本类型用
/// [`Self::capability_kernel`] / [`Self::provider_runner`] 从同一份共享状态
/// 派生出它们的执行引擎。
///
/// 状态与 [`crate::ActionRuntime`] 共享（`Arc`），但与 Surface 打开
/// （[`crate::surface::SurfaceManager`]）完全独立。
pub(crate) struct ActionInvoker {
    /// 动作与能力注册表。
    registry: Arc<RwLock<ActionRegistry>>,
    /// 活动调用表（用于外部取消）。
    active: Arc<tokio::sync::Mutex<HashMap<InvocationId, ActiveEntry>>>,
    /// 搜索代次取消槽：记录当前搜索代次与其取消令牌。
    search_cancel: std::sync::Mutex<Option<(QueryGeneration, CancellationToken)>>,
    /// 设置快照提供者；`None` 表示设置系统不可用（所有调用拿到空快照）。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    /// secret 读取器；`None` 时 `ctx.secret()` 恒为 `None`。
    secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
    /// 插件目录提供者。
    paths: Arc<dyn PluginPaths>,
    /// 宿主当前主题；新建插件上下文时复制。
    theme: Arc<std::sync::RwLock<flick_domain::ThemeMode>>,
    /// 可选插件数据存储；注入后每个上下文都会携带。
    plugin_data:
        Arc<std::sync::RwLock<Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>>>,
    /// 宿主注入的平台能力；可在运行时追加，构造上下文时取快照。
    platform: Arc<std::sync::RwLock<Option<Arc<dyn PluginPlatform>>>>,
}

/// 一次动作调用所需的最小运行时上下文。
///
/// 抽出来是为了让调用逻辑能被 `tokio::task::JoinSet::spawn`：
/// `JoinSet` 要求任务 `'static`，而 `&ActionInvoker` 不是。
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

impl ActionInvoker {
    /// 创建一个调用引擎。
    ///
    /// `host_info` 用于装入带 `NoopNotifier` 的默认平台门面；宿主启动后可调用
    /// [`Self::set_platform`] 换成通知器可用的门面。
    pub(crate) fn new(
        registry: Arc<RwLock<ActionRegistry>>,
        host_info: Arc<flick_domain::HostInfo>,
        paths: Arc<dyn PluginPaths>,
    ) -> Self {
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
            registry,
            active: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            search_cancel: std::sync::Mutex::new(None),
            settings: Arc::new(std::sync::RwLock::new(None)),
            secrets: Arc::new(std::sync::RwLock::new(None)),
            paths,
            theme: Arc::new(std::sync::RwLock::new(flick_domain::ThemeMode::Dark)),
            plugin_data: Arc::new(std::sync::RwLock::new(None)),
            platform: Arc::new(std::sync::RwLock::new(Some(default_platform))),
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

    /// 从共享状态派生能力解析快照（[`crate::capabilities`] 的执行引擎）。
    pub(crate) fn capability_kernel(&self) -> CapabilityKernel {
        CapabilityKernel::new(
            Arc::clone(&self.registry),
            Arc::clone(&self.settings),
            Arc::clone(&self.secrets),
            Arc::clone(&self.paths),
            self.theme(),
            self.plugin_data_store(),
            self.platform(),
        )
    }

    /// 从共享状态派生搜索 Provider 执行引擎（[`crate::search_providers`]）。
    pub(crate) fn provider_runner(&self) -> SearchProviderRunner {
        SearchProviderRunner::new(Arc::clone(&self.registry), Arc::clone(&self.settings))
    }

    /// 注入宿主平台能力；随后新建的插件上下文即可通过 `ctx.platform()` 使用。
    pub(crate) fn set_platform(&self, platform: Arc<dyn PluginPlatform>) {
        if let Ok(mut current) = self.platform.write() {
            *current = Some(platform);
        }
    }

    /// 读取宿主平台能力快照。
    pub(crate) fn platform(&self) -> Option<Arc<dyn PluginPlatform>> {
        self.platform
            .read()
            .map(|guard| guard.clone())
            .unwrap_or(None)
    }

    /// 更新宿主主题；随后新建的插件上下文会使用新主题。
    pub(crate) fn set_theme(&self, theme: flick_domain::ThemeMode) {
        if let Ok(mut current) = self.theme.write() {
            *current = theme;
        }
    }

    /// 读取宿主当前主题。
    pub(crate) fn theme(&self) -> flick_domain::ThemeMode {
        self.theme
            .read()
            .map(|theme| *theme)
            .unwrap_or(flick_domain::ThemeMode::Dark)
    }

    /// 注入插件数据存储；随后新建的插件上下文都会携带它。
    pub(crate) fn set_plugin_data_store(
        &self,
        store: Arc<dyn flick_domain::plugin_data::PluginDataStore>,
    ) {
        if let Ok(mut slot) = self.plugin_data.write() {
            *slot = Some(store);
        }
    }

    /// 读取当前插件数据存储。
    pub(crate) fn plugin_data_store(
        &self,
    ) -> Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>> {
        self.plugin_data.read().ok().and_then(|slot| slot.clone())
    }

    /// 注入设置快照提供者（由 daemon 适配 `SettingsService` 得到）。
    pub(crate) fn set_settings_provider(&self, provider: Arc<dyn SettingsProvider>) {
        *self.settings.write().unwrap() = Some(provider);
    }

    /// 注入 secret 读取器（实时解密，不进入快照）。
    pub(crate) fn set_settings_secrets(&self, reader: Arc<dyn SettingSecretReader>) {
        *self.secrets.write().unwrap() = Some(reader);
    }

    /// 设置系统是否已注入。
    pub(crate) fn has_settings(&self) -> bool {
        self.settings.read().unwrap().is_some()
    }

    /// 构造一个带设置快照的插件上下文。
    pub(crate) fn context_with(&self, cancellation: CancellationToken, plugin_id: &str) -> PluginContext {
        self.capability_kernel()
            .context_for(cancellation, plugin_id, 0)
    }

    /// 订阅某插件的设置变更。
    ///
    /// 首次 `borrow()` 即当前快照；之后每次该命名空间 revision 变化推送新快照。
    /// 未注入 provider 时返回一个只含空快照、不再更新的接收端。
    pub(crate) fn watch_settings(
        &self,
        plugin_id: &str,
    ) -> tokio::sync::watch::Receiver<ConfigSnapshot> {
        let (tx, rx) =
            tokio::sync::watch::channel(crate::settings::snapshot_for(&self.settings, plugin_id));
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

    /// 调用一个动作。
    ///
    /// 委托给 [`InvocationCore::invoke`]：查找处理器、生成取消令牌、将处理器
    /// 的完成与截止时间、外部取消竞速。返回原始 [`ActionOutcome`]；若动作请求
    /// 打开 Surface，由 [`crate::ActionRuntime`] 转到 surface 侧打开。
    pub(crate) async fn invoke(
        &self,
        request: ActionRequest,
        parent_token: Option<CancellationToken>,
    ) -> ActionOutcome {
        self.core().invoke(request, parent_token).await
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
    pub(crate) async fn search_invoke(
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

    /// 取消正在执行中的调用。
    ///
    /// 如果找到了该调用且其取消令牌是首次收到信号
    /// （即此前尚未取消），则返回 `true`。
    pub(crate) async fn cancel(&self, invocation_id: InvocationId) -> bool {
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

    /// 当前在途调用数量（测试观察用）。
    #[cfg(test)]
    pub(crate) async fn active_count(&self) -> usize {
        self.active.lock().await.len()
    }
}

impl InvocationCore {
    /// 把自身字段拼成能力解析快照（[`crate::capabilities`]），供上下文构造与能力调用使用。
    fn kernel(&self) -> CapabilityKernel {
        CapabilityKernel::new(
            Arc::clone(&self.registry),
            Arc::clone(&self.settings),
            Arc::clone(&self.secrets),
            Arc::clone(&self.paths),
            self.theme,
            self.plugin_data.clone(),
            self.platform.clone(),
        )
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
    use crate::runtime::ActionRuntime;
    use flick_domain::*;
    use flick_plugin::{ActionSpec, Plugin};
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
                name: "Hang".into(),
                ..PluginManifest::minimal("flick.test.hang")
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

        assert_eq!(
            runtime.invoker().active_count().await,
            0,
            "dropped invoke must not leak its active entry"
        );
    }
}

#[cfg(test)]
mod path_input_tests {
    //! 校验调用入口的 `PathCandidate -> File` 归一化。

    use super::*;
    use crate::runtime::ActionRuntime;
    use flick_domain::*;
    use flick_plugin::{ActionSpec, Plugin};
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
                name: "Path".into(),
                ..PluginManifest::minimal("flick.test.path")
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
                InputMatcher::Files {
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
    use crate::runtime::ActionRuntime;
    use flick_domain::*;
    use flick_plugin::{ActionSpec, Plugin};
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
                name: "Policy".into(),
                ..PluginManifest::minimal(self.id)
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
            if runtime.invoker().active_count().await > 0 {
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
            if runtime.invoker().active_count().await == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            runtime.invoker().active_count().await,
            0,
            "所有调用结束后 active 表应为空"
        );
    }
}
