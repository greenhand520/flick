//! [`ActionRuntime`] — 编排路由、注册和生命周期，并把各侧契合起来。
//!
//! 拆分后的职责边界：
//!
//! - 动作调用（含搜索阶段调用、取消与并发门禁）在 [`crate::actions`]；
//! - 能力调用（门禁链、提供方上下文、调用器注入）在 [`crate::capabilities`]；
//! - 搜索 Provider 执行（并发派发、超时、启用过滤）在 [`crate::search_providers`]；
//! - Surface 打开与会话管理在 [`crate::surface`]；
//! - 本文件只做编排：注册表、插件目录、生命周期、注册失败记录，以及各侧的
//!   衔接点——动作返回 [`ActionOutcome::OpenSurface`] 时把打开
//!   请求转交 surface 侧；能力调用与搜索 Provider 执行分别经动作调用侧的
//!   共享状态派生执行引擎后调用。

use crate::actions::ActionInvoker;
use crate::registry::ActionRegistry;
use crate::surface::{SurfaceManager, SurfaceManifestInfo};
use flick_domain::settings::{ConfigSnapshot, SettingSecretReader};
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionInput, ActionOutcome, ActionRequest,
    DependencyStatus, InputContext, InputType, InvocationId, NativeSurfaceMeta, PluginPaths,
    PluginPlatform, PluginRegistrationFailure, QueryGeneration, RouteItem, SurfaceOpen,
    SurfaceSessionId,
};
use flick_plugin::{
    ActionHandler, Plugin, PluginLifecycle, PluginRegistrationError, SettingsProvider,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

// 拆分后的兼容再导出：调用常量与工具已移居各模块，这里保留
// `flick_runtime::runtime::*` 旧路径可用。
pub use crate::actions::{uri_to_path, MAX_EXECUTION_ITEMS_PER_ACTION, SEARCH_INVOKE_TIMEOUT_MS};
pub use crate::capabilities::MAX_CAPABILITY_DEPTH;
pub use crate::search_providers::SEARCH_PROVIDER_TIMEOUT_MS;

/// Flick 运行时。
///
/// 将 [`ActionRegistry`] 保存在 `Arc<RwLock<_>>` 之后，以便
/// 在任务之间共享，并允许动态重新注册。
///
/// 动作调用状态（在途调用表等）由 [`ActionInvoker`] 持有，
/// 因此可以从任意任务中取消它们；Surface 会话由 [`SurfaceManager`] 持有。
/// 两侧彼此独立，只在这里（[`Self::invoke`] 的 `OpenSurface` 桥接）契合。
pub struct ActionRuntime {
    registry: Arc<RwLock<ActionRegistry>>,
    /// 动作调用引擎（在途调用、搜索代次、能力调用、搜索 Provider）。
    actions: ActionInvoker,
    /// Surface 打开引擎（会话、原生 Surface 元数据）。
    surfaces: SurfaceManager,
    /// 插件目录快照；注册与依赖解析后刷新，仅供宿主主页快照聚合读取。
    /// 不注入插件上下文——插件无法枚举宿主已装插件（硬约束 C3）。
    catalog: Arc<std::sync::RwLock<Arc<crate::catalog::CatalogSnapshot>>>,
    /// 设置变更监听的守护任务；重复激活时先取消旧的，避免叠加订阅。
    lifecycle_watchers: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// 本次进程内的插件注册失败记录。
    ///
    /// 使用同步 `Mutex`：写入只发生在注册路径，临界区不 `.await`。
    registration_failures: std::sync::Mutex<Vec<PluginRegistrationFailure>>,
}

impl ActionRuntime {
    /// 创建一个具有空注册表的新运行时。
    ///
    /// `host_info` 仍为构造入参，用于装入带 `NoopNotifier` 的默认平台门面；
    /// 宿主启动后可调用 [`Self::set_platform`] 换成通知器可用的门面。
    pub fn new(host_info: Arc<flick_domain::HostInfo>, paths: Arc<dyn PluginPaths>) -> Self {
        let registry = Arc::new(RwLock::new(ActionRegistry::new()));
        Self {
            actions: ActionInvoker::new(Arc::clone(&registry), host_info, paths),
            surfaces: SurfaceManager::new(),
            registry,
            catalog: Arc::new(std::sync::RwLock::new(Arc::new(
                crate::catalog::CatalogSnapshot::default(),
            ))),
            lifecycle_watchers: std::sync::Mutex::new(Vec::new()),
            registration_failures: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// 测试用：取出动作调用引擎（观察在途调用表等内部状态）。
    #[cfg(test)]
    pub(crate) fn invoker(&self) -> &ActionInvoker {
        &self.actions
    }

    // ── 平台 / 主题 / 数据 / 设置（委托动作调用侧） ────────────

    /// 注入宿主平台能力；随后新建的插件上下文即可通过 `ctx.platform()` 使用。
    pub fn set_platform(&self, platform: Arc<dyn PluginPlatform>) {
        self.actions.set_platform(platform);
    }

    /// 读取宿主平台能力快照。
    pub fn platform(&self) -> Option<Arc<dyn PluginPlatform>> {
        self.actions.platform()
    }

    /// 更新宿主主题；随后新建的插件上下文会使用新主题。
    pub fn set_theme(&self, theme: flick_domain::ThemeMode) {
        self.actions.set_theme(theme);
    }

    /// 读取宿主当前主题。
    pub fn theme(&self) -> flick_domain::ThemeMode {
        self.actions.theme()
    }

    /// 注入插件数据存储；随后新建的插件上下文都会携带它。
    pub fn set_plugin_data_store(
        &self,
        store: Arc<dyn flick_domain::plugin_data::PluginDataStore>,
    ) {
        self.actions.set_plugin_data_store(store);
    }

    /// 读取当前插件数据存储。
    pub fn plugin_data_store(&self) -> Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>> {
        self.actions.plugin_data_store()
    }

    /// 注入设置快照提供者（由 daemon 适配 `SettingsService` 得到）。
    pub fn set_settings_provider(&self, provider: Arc<dyn SettingsProvider>) {
        self.actions.set_settings_provider(provider);
    }

    /// 注入 secret 读取器（实时解密，不进入快照）。
    pub fn set_settings_secrets(&self, reader: Arc<dyn SettingSecretReader>) {
        self.actions.set_settings_secrets(reader);
    }

    /// 订阅某插件的设置变更。
    ///
    /// 首次 `borrow()` 即当前快照；之后每次该命名空间 revision 变化推送新快照。
    /// 未注入 provider 时返回一个只含空快照、不再更新的接收端。
    pub fn watch_settings(&self, plugin_id: &str) -> tokio::sync::watch::Receiver<ConfigSnapshot> {
        self.actions.watch_settings(plugin_id)
    }

    // ── 注册 ────────────────────────────────────────────────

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
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_providers(plugin, kind, providers)
        })
        .await
    }

    /// 注册通过 `plugins/plugins.toml` 配置的外部插件。
    ///
    /// 宿主强制把类型标记为 `PluginKind::ExtRust`，与内置插件区分。
    pub async fn register_external_plugin(
        &self,
        plugin: &dyn Plugin,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_kind(plugin, flick_domain::PluginKind::ExtRust)
        })
        .await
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
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_kind(plugin, kind)
        })
        .await
    }

    /// 三个注册入口的公共骨架：持注册表写锁执行 `register`、刷新读侧
    /// catalog、按结果记账（成功清失败记录，失败上报
    /// [`PluginRegistrationFailure`]），最后原样返回注册结果。
    async fn register_and_record<F>(
        &self,
        manifest: &flick_domain::PluginManifest,
        register: F,
    ) -> Result<(), PluginRegistrationError>
    where
        F: FnOnce(&mut ActionRegistry) -> Result<(), PluginRegistrationError>,
    {
        let result = {
            let mut registry = self.registry.write().await;
            let result = register(&mut *registry);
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

    // ── 目录 ────────────────────────────────────────────────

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
        let surfaces = self.surfaces.surface_descriptors();
        let snapshot = registry.catalog_snapshot(surfaces);
        *self.catalog.write().unwrap() = snapshot;
    }

    // ── 生命周期 ────────────────────────────────────────────

    /// 启动时统一激活所有有生命周期的插件；单个失败只记录，不阻止其它插件。
    ///
    /// 激活成功且设置系统可用时，顺带为该插件订阅设置变更并转发给
    /// [`PluginLifecycle::on_settings_changed`]。
    pub async fn activate_all_plugins(&self) {
        let lifecycles = {
            let reg = self.registry.read().await;
            reg.plugin_lifecycles()
        };
        // 重复激活时先停掉上一轮的监听任务，避免同一插件叠加多条订阅。
        self.stop_lifecycle_watchers();
        let has_settings = self.actions.has_settings();
        for (plugin_id, lifecycle) in lifecycles {
            let ctx = self
                .actions
                .context_with(CancellationToken::new(), &plugin_id);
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

    // ── 依赖与诊断 ──────────────────────────────────────────

    /// 解析所有插件的依赖关系并应用到注册表。
    ///
    /// 必需依赖缺失的插件会被标记为不可用，其动作从注册表移除
    /// （不可搜索、不可调用）；manifest 保留以便诊断。返回全部
    /// `DependencyMissing` 错误，不短路。
    pub async fn resolve_dependencies(&self) -> Vec<PluginRegistrationError> {
        let (errors, names) = {
            let mut registry = self.registry.write().await;
            let errors = registry.resolve_dependencies();
            let names: HashMap<String, String> = registry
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

    // ── 路由与搜索 ──────────────────────────────────────────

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

    /// 返回某动作的可见性；未注册返回 `None`。供「最近使用」判定是否为 `Public`。
    pub async fn action_visibility(
        &self,
        action_id: &ActionId,
    ) -> Option<flick_domain::ActionVisibility> {
        self.registry.read().await.action_visibility(action_id)
    }

    /// 搜索阶段执行：对所有 `search_invocable` Action **并行**调用。
    ///
    /// 这些 Action 必须只读、无副作用；每个 Action 的结果经
    /// `execution_route_items` 归一化为 [`RouteItem`] 执行项。
    /// 错误、超时与取消只记录日志并丢弃，不影响其它 Action。
    ///
    /// 新代次进来时先取消旧代次的在途调用（`generation` 由协调器透传）。
    /// 跨父 Action 的顺序不在这里保证：`JoinSet` 先完成的先返回，
    /// 排序由 Presenter 按父项位置决定。
    pub async fn search_invoke(
        &self,
        generation: QueryGeneration,
        input: ActionInput,
    ) -> Vec<RouteItem> {
        self.actions.search_invoke(generation, input).await
    }

    /// 派发命中的动态 Provider（按触发词过滤，如网页搜索）。
    ///
    /// 插件本身不再是搜索结果：插件页 Surface 已删除，插件清单改由主页的
    /// 「我的插件」页展示，单个插件的贡献仍可经
    /// [`ActionRuntime::catalog_snapshot`] 读到。
    pub async fn search_providers(
        &self,
        context: &InputContext,
    ) -> Vec<flick_domain::SearchResult> {
        self.actions.provider_runner().search_providers(context).await
    }

    // ── 调用与 Surface 的契合点 ─────────────────────────────

    /// 调用一个动作。
    ///
    /// 委托给 [`ActionInvoker::invoke`] 执行；若动作请求打开 Surface，
    /// 则复用 [`Self::open_surface`] 完成渲染与会话创建，返回
    /// [`flick_domain::InvokeOutcome::SurfaceOpened`]。这就是动作调用侧
    /// （[`crate::actions`]）与界面侧（[`crate::surface`]）的契合点。
    pub async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        let action_id = request.action_id.clone();
        let outcome = self.actions.invoke(request, None).await;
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
    /// 请改用 [`flick_domain::PluginContext::capability_invoker`]，那里的调用方
    /// 身份由宿主绑定，插件无法伪造。
    pub async fn resolve_capability(
        &self,
        caller_plugin_id: &str,
        request: &flick_domain::CapabilityRequest,
    ) -> Result<flick_domain::CapabilityResponse, flick_domain::CapabilityError> {
        self.actions
            .capability_kernel()
            .resolve(caller_plugin_id, request, 0)
            .await
    }

    /// 取消正在执行中的调用。
    ///
    /// 如果找到了该调用且其取消令牌是首次收到信号
    /// （即此前尚未取消），则返回 `true`。
    pub async fn cancel(&self, invocation_id: InvocationId) -> bool {
        self.actions.cancel(invocation_id).await
    }

    // ── Surface 打开（委托界面侧） ──────────────────────────

    /// 直接打开一个 Surface（顶层打开，不记录来源）。
    ///
    /// 必须携带目标 Surface 所属插件 id，宿主按 `(plugin_id, surface_id)` 精确解析；
    /// 不再支持按全局唯一 `surface_id` 模糊扫描。
    pub async fn open_surface(
        &self,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<SurfaceOpen, String> {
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
    ) -> Result<SurfaceOpen, String> {
        // Surface 的展示信息（名称、图标）取自所属插件。
        let manifest = {
            let reg = self.registry.read().await;
            let info = reg.manifest(plugin_id);
            SurfaceManifestInfo {
                plugin_icon: info.and_then(|m| m.icon.clone()),
                // 谁画这扇窗：进程内插件由宿主建视图，进程外插件在自己的进程里开窗。
                rendered_by_plugin: info.is_some_and(|m| m.kind.renders_in_plugin_process()),
            }
        };
        self.surfaces
            .open_surface_from(origin, plugin_id, surface_id, params, manifest)
            .await
    }

    /// 关闭一个 Surface 会话（幂等）：仅移除会话记录。
    /// 原生视图的生命周期由外壳负责（视图销毁即释放资源）。
    pub async fn surface_closed(&self, session_id: SurfaceSessionId) {
        self.surfaces.surface_closed(session_id).await;
    }

    // ── 原生 Surface 元数据 ─────────────────────────────────

    /// 注入原生 Surface 元数据并刷新插件目录快照。
    ///
    /// 声明式 UI 删除后，Surface 展示信息由原生注册表提供；这里保存宿主侧快照，
    /// 供后续 `refresh_catalog` 重建目录。
    pub fn set_native_surface_metadata(
        &self,
        entries: Vec<(String, String, NativeSurfaceMeta)>,
    ) {
        self.surfaces.set_native_surface_metadata(entries);
        if let Ok(registry) = self.registry.try_read() {
            self.refresh_catalog(&registry);
        }
    }

    /// 按 `(plugin_id, surface_id)` 读取原生 Surface 元数据。
    pub fn native_surface_meta(
        &self,
        plugin_id: &str,
        surface_id: &str,
    ) -> Option<NativeSurfaceMeta> {
        self.surfaces.native_surface_meta(plugin_id, surface_id)
    }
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
