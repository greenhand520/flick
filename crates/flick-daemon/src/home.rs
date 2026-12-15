//! 主页快照聚合服务。
//!
//! 设计文档《主页与统一搜索框设计》§8：主页需要的插件、动作、快捷键、
//! 设置、最近使用与数据目录由宿主一次性聚合成 [`HomeSnapshot`]，
//! 外壳只负责渲染，不直接访问文件系统或设置库。

use std::collections::BTreeMap;
use std::sync::Arc;

use flick_application::invocation::InvocationService;
use flick_domain::{
    ActionEntry, ActionError, ActionId, ActionOutcome, Deadline, Entry,
    HomeSnapshot,
    HostToUi, InvocationId, InvocationRequest, InvocationResult, InvocationSource,
    PluginCatalog, PluginSize, PluginUsage, RecentEntry, SettingKey, SettingKind,
    SettingNamespace, SettingSchema, SettingSnapshot, SettingValue, SettingsPageEntry, UsageStore,
};
use flick_runtime::ActionRuntime;
use flick_settings::core_schema::core_schema_with_themes;
use flick_settings::theme::ThemeLibrary;
use flick_settings::SettingsService;

use flick_data::dir_size;

/// 主页快照与搜索面板「最近使用」一行保留的条数。
pub const HOME_RECENT_LIMIT: usize = 10;

/// 主页快照聚合器；字段全部为只读依赖，方法可并发调用。
pub struct HomeService {
    /// 动作与插件目录的唯一来源。
    runtime: Arc<ActionRuntime>,
    /// 复用统一调用链路执行主页条目。
    invocation: InvocationService,
    /// 设置系统；未初始化时为 `None`（偏好设置页显示空态）。
    settings: Option<Arc<SettingsService>>,
    /// 数据目录，用于统计插件体积与展示四个根路径。
    dirs: flick_data::DataDirectories,
    /// 全局快捷键存储。
    hotkeys: Arc<flick_data::HotkeyStore>,
    /// 使用统计，用于「最近使用」。
    usage: Arc<dyn UsageStore>,
}

impl HomeService {
    /// 组装服务。
    pub fn new(
        runtime: Arc<ActionRuntime>,
        invocation: InvocationService,
        settings: Option<Arc<SettingsService>>,
        dirs: flick_data::DataDirectories,
        hotkeys: Arc<flick_data::HotkeyStore>,
        usage: Arc<dyn UsageStore>,
    ) -> Self {
        Self {
            runtime,
            invocation,
            settings,
            dirs,
            hotkeys,
            usage,
        }
    }

    /// 聚合一次完整快照。
    ///
    /// 目录体积统计是阻塞 IO，统一丢进 `spawn_blocking`，避免卡住 UI 工作线程。
    pub async fn snapshot(&self) -> Result<HomeSnapshot, String> {
        let snapshot = self.runtime.plugins_snapshot();
        let unavailable: std::collections::HashSet<String> = self
            .runtime
            .unavailable_plugin_ids()
            .await
            .into_iter()
            .collect();
        // 依赖失败的插件只出现在失败区，不参与体积统计、动作列表与条形图。
        let plugin_ids: Vec<String> = snapshot
            .plugin_ids()
            .into_iter()
            .filter(|id| !unavailable.contains(id))
            .collect();

        // 先把插件 id 与目录三元组收集出来，再一次性丢给阻塞线程池。
        let mut targets: Vec<(String, std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)> =
            Vec::with_capacity(plugin_ids.len());
        for plugin_id in &plugin_ids {
            let data = self.dirs.plugin_dir(plugin_id).map_err(|e| e.to_string())?;
            let cache = self
                .dirs
                .plugin_cache_dir(plugin_id)
                .map_err(|e| e.to_string())?;
            let tmp = self
                .dirs
                .plugin_tmp_dir(plugin_id)
                .map_err(|e| e.to_string())?;
            targets.push((plugin_id.clone(), data, cache, tmp));
        }
        let sizes = tokio::task::spawn_blocking(move || {
            let mut sizes: BTreeMap<String, PluginSize> = BTreeMap::new();
            for (plugin_id, data, cache, tmp) in targets {
                sizes.insert(
                    plugin_id,
                    PluginSize {
                        data: dir_size(&data),
                        cache: dir_size(&cache),
                        tmp: dir_size(&tmp),
                        // 插件本体（二进制/资源）当前不由宿主管理，恒为 0。
                        body: 0,
                    },
                );
            }
            sizes
        })
        .await
        .map_err(|error| format!("size scan failed: {error}"))?;

        let mut plugins: Vec<PluginUsage> = Vec::with_capacity(plugin_ids.len());
        let mut actions: Vec<ActionEntry> = Vec::new();
        for plugin_id in &plugin_ids {
            let Some(contributions) = snapshot.contributions(plugin_id) else {
                continue;
            };
            plugins.push(PluginUsage {
                plugin_id: plugin_id.clone(),
                name: contributions.name.clone(),
                version: contributions.version.clone(),
                author: contributions.author.clone(),
                action_count: contributions.actions.len(),
                surface_count: contributions.surfaces.len(),
                size: sizes.get(plugin_id).copied().unwrap_or_default(),
            });
            for metadata in &contributions.actions {
                actions.push(ActionEntry {
                    action_id: metadata.id.clone(),
                    title: metadata.title.clone(),
                    plugin_id: plugin_id.clone(),
                });
            }
        }
        // 概览条形图按总占用从大到小；同分时按 id 保证顺序稳定。
        plugins.sort_by(|a, b| {
            b.size
                .total()
                .cmp(&a.size.total())
                .then_with(|| a.plugin_id.cmp(&b.plugin_id))
        });
        actions.sort_by(|a, b| {
            a.plugin_id
                .cmp(&b.plugin_id)
                .then_with(|| a.title.cmp(&b.title))
        });

        let shortcuts = self.hotkeys.load().unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to load hotkey bindings for home snapshot");
            Vec::new()
        });

        let settings = self.collect_settings(&snapshot);
        let recent = self.collect_recent(&snapshot);
        let themes = ThemeLibrary::new(self.dirs.config_root().join("theme")).options();

        Ok(HomeSnapshot {
            plugins,
            shortcuts,
            actions,
            settings,
            recent,
            themes,
            paths: vec![
                (
                    "config".to_string(),
                    self.dirs.config_root().display().to_string(),
                ),
                (
                    "data".to_string(),
                    self.dirs.data_root().display().to_string(),
                ),
                (
                    "cache".to_string(),
                    self.dirs.cache_root().display().to_string(),
                ),
                (
                    "runtime".to_string(),
                    self.dirs.runtime_root().display().to_string(),
                ),
            ],
            plugin_failures: self.runtime.registration_failures(),
        })
    }

    /// 执行主页/最近使用发起的一次统一调用（无查询代次）。
    ///
    /// 与搜索面板共用 [`Entry`] 模型：普通动作瓦片（`item_id` 为空）执行后记一次
    /// 使用；最近使用项（`item_id` 非空）重执行且**不**重复记使用（避免刷高
    /// frecency），失败时把该条从最近使用摘掉。仍然走 [`InvocationService`]，
    /// 保证 Surface/NeedsInput 等结果与搜索路径一致。
    pub async fn invoke_entry(&self, invocation_id: InvocationId, entry: Entry) -> HostToUi {
        let action_id = entry
            .action_id()
            .cloned()
            .unwrap_or_else(|| ActionId::from_static(""));
        let item_id = entry
            .as_invocation_key()
            .map(|(_, id)| id)
            .unwrap_or_default();
        let request = InvocationRequest {
            invocation_id,
            target: entry.into_target(),
            source: InvocationSource::Internal,
            deadline: Deadline::from_secs(30),
        };
        let outcome = match self.invocation.invoke(request).await {
            InvocationResult::Completed(outcome) => outcome,
            InvocationResult::SurfaceOpened(open) => {
                // 首开 Surface 与搜索路径走同一个 Host 事件；成功即视为一次使用。
                if item_id.is_empty() {
                    self.usage.record_use(&action_id);
                }
                return HostToUi::SurfaceOpened {
                    from_session_id: None,
                    surface_id: open.surface_id.clone(),
                    open,
                };
            }
            InvocationResult::NeedsInput { ui, prefill, .. } => ActionOutcome::NeedsInput {
                field: ui.label.clone(),
                label: ui.label,
                placeholder: ui.placeholder,
                prefill,
            },
            InvocationResult::TargetNotFound { .. } | InvocationResult::Invalid { .. } => {
                ActionOutcome::Error(ActionError::UnknownAction {
                    action_id: action_id.to_string(),
                })
            }
        };
        let failed = matches!(outcome, ActionOutcome::Error(_));
        if !failed && item_id.is_empty() {
            // 普通动作瓦片：记一次使用，主页「最近使用」才有数据。
            self.usage.record_use(&action_id);
        }
        if failed && !item_id.is_empty() {
            // 最近使用项失效：摘掉这条记录，前端据此刷新。
            self.usage.forget(&action_id, &item_id);
        }
        let plugin_icon = self.runtime.plugin_icon(&action_id).await;
        HostToUi::InvocationCompleted {
            invocation_id,
            plugin_icon,
            outcome,
        }
    }

    /// 写入一个设置值；失败时把 `SettingsError` 转成可读字符串。
    pub fn set_setting(&self, key: &SettingKey, value: SettingValue) -> Result<(), String> {
        let Some(service) = &self.settings else {
            return Err("settings service is not initialized".to_string());
        };
        service
            .set(key, value)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// 把一个设置项重置为声明默认值。
    pub fn reset_setting(&self, key: &SettingKey) -> Result<(), String> {
        let Some(service) = &self.settings else {
            return Err("settings service is not initialized".to_string());
        };
        service
            .reset_key(key)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// 导入一个 `.flick_theme` 文件，并刷新 core schema 中 `theme.name` 的可选值。
    pub async fn import_theme(
        &self,
        path: String,
    ) -> Result<flick_domain::theme::ThemeOption, String> {
        let dirs = self.dirs.clone();
        let settings = self.settings.clone();
        tokio::task::spawn_blocking(move || {
            let library = ThemeLibrary::new(dirs.config_root().join("theme"));
            let option = library
                .import(std::path::Path::new(&path))
                .map_err(|error| error.to_string())?;
            if let Some(service) = settings {
                let version = env!("CARGO_PKG_VERSION");
                service
                    .register_schema(core_schema_with_themes(&library.options()), version, version)
                    .map_err(|error| error.to_string())?;
            }
            Ok(option)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// 组装设置分组：`core` 在前，插件按 id 升序；secret 值一律剔除。
    fn collect_settings(
        &self,
        snapshot: &std::sync::Arc<flick_runtime::PluginsSnapshot>,
    ) -> Vec<SettingsPageEntry> {
        let Some(service) = &self.settings else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for namespace in service.registered_namespaces() {
            let Some(schema) = service.schema(&namespace) else {
                continue;
            };
            // 没有设置项的插件不进设置页：空分组只会让用户多点一次。
            if schema.declarations.is_empty() {
                continue;
            }
            let Ok(settings) = service.list(&namespace) else {
                tracing::warn!(%namespace, "failed to read settings for home snapshot");
                continue;
            };
            let label = namespace_label(&schema.namespace, snapshot);
            // 插件若声明了 settings_surface，设置页据此显示「打开设置界面」入口。
            let settings_surface = plugin_settings_surface(&schema.namespace, snapshot);
            entries.push(settings_page_entry(&schema, settings, label, settings_surface));
        }
        // `registered_namespaces()` 只是字符串序，这里显式保证 `core` 恒在最前。
        entries.sort_by(|a, b| a.namespace.cmp(&b.namespace));
        entries
    }

    /// 重新计算「最近使用」一行；标题来自 snapshot，解析不到的动作直接丢弃。
    ///
    /// 同步读 SQLite（`SqliteUsageStore::recent`），调用方在异步上下文里必须用
    /// `spawn_blocking` 包一层，避免阻塞执行器。
    pub fn recent_entries(&self) -> Vec<RecentEntry> {
        let snapshot = self.runtime.plugins_snapshot();
        self.collect_recent(&snapshot)
    }

    /// 把使用统计转成「最近使用」条目；标题解析不到的动作直接丢弃。
    fn collect_recent(
        &self,
        snapshot: &std::sync::Arc<flick_runtime::PluginsSnapshot>,
    ) -> Vec<RecentEntry> {
        collect_recent_entries(self.usage.as_ref(), snapshot)
    }
}

/// 从使用统计与插件目录聚合「最近使用」条目。
///
/// 只有 `Public` 动作参与：`Internal` 动作（如文件搜索 provider 背后的内部动作）
/// 既不应记录也不应展示，这里在标题表构建阶段就跳过它们。
pub(crate) fn collect_recent_entries(
    usage: &dyn UsageStore,
    snapshot: &flick_runtime::PluginsSnapshot,
) -> Vec<RecentEntry> {
    let mut titles: BTreeMap<String, (String, String, String, Option<String>)> = BTreeMap::new();
    for plugin_id in snapshot.plugin_ids() {
        let Some(contributions) = snapshot.contributions(&plugin_id) else {
            continue;
        };
        for metadata in &contributions.actions {
            // Internal 动作（如文件搜索 provider 背后的内部动作）不进入最近使用。
            if metadata.visibility != flick_domain::ActionVisibility::Public {
                continue;
            }
            titles.insert(
                metadata.id.as_str().to_string(),
                (
                    metadata.title.clone(),
                    plugin_id.clone(),
                    contributions.name.clone(),
                    contributions.icon.clone(),
                ),
            );
        }
    }
    // 每条记录对应一个可执行方块：普通动作按 action 去重；provider 结果按
    // `(action, item)` 各成一条，点击时重新激活该 item。
    usage
        .recent(HOME_RECENT_LIMIT)
        .into_iter()
        .filter_map(|record| {
            let has_item = !record.item_id.is_empty();
            // 展示信息优先取记录自带覆盖（provider 结果），否则回退插件目录。
            let resolved = match (
                &record.title_override,
                &record.plugin_id_override,
                &record.plugin_name_override,
            ) {
                (Some(title), Some(plugin_id), Some(plugin_name)) => Some((
                    title.clone(),
                    plugin_id.clone(),
                    plugin_name.clone(),
                    record.icon_override.clone(),
                )),
                _ => titles.get(record.action_id.as_str()).cloned(),
            };
            // provider 结果即使父动作是 Internal 也允许展示（内部动作本身不可见，
            // 但用户点过的具体结果可见）；解析不到标题的动作直接丢弃。
            let (title, plugin_id, plugin_name, plugin_icon) = resolved?;
            Some(RecentEntry {
                action_id: record.action_id.clone(),
                title,
                plugin_id,
                plugin_name,
                plugin_icon,
                item_id: has_item.then(|| record.item_id.clone()),
                handle: has_item.then(|| record.handle.clone()).flatten(),
                used_at_secs: record.last_used_secs,
            })
        })
        .collect()
}

/// 把设置快照转成主页分组：剔除 `secret` 值；非 Accelerator 项缺值时回填声明默认值；
/// Accelerator 项只反映「库里显式配置的值」，未配置就不出现（设置页显示空）。
///
/// `settings_surface` 是该插件声明的「设置界面」Surface id（`None` 表示没有）。
pub(crate) fn settings_page_entry(
    schema: &SettingSchema,
    snapshot: SettingSnapshot,
    label: String,
    settings_surface: Option<String>,
) -> SettingsPageEntry {
    let mut values = snapshot.values;
    let mut configured = Vec::new();
    for declaration in &schema.declarations {
        if declaration.secret && values.remove(&declaration.key).is_some() {
            configured.push(declaration.key.clone());
        }
    }
    for declaration in &schema.declarations {
        if declaration.secret || matches!(declaration.kind, SettingKind::Accelerator) {
            continue;
        }
        if !values.contains_key(&declaration.key) {
            if let Some(default) = &declaration.default {
                values.insert(declaration.key.clone(), default.clone());
            }
        }
    }
    SettingsPageEntry {
        namespace: schema.namespace.clone(),
        label,
        declarations: schema.declarations.clone(),
        values,
        configured,
        settings_surface,
    }
}

/// 分组标题：`core` 显示「通用」，插件显示插件名，找不到就退回 id。
fn namespace_label(
    namespace: &SettingNamespace,
    snapshot: &std::sync::Arc<flick_runtime::PluginsSnapshot>,
) -> String {
    match namespace {
        SettingNamespace::Core => "通用".to_string(),
        SettingNamespace::Plugin(id) => snapshot
            .contributions(id)
            .map(|contributions| contributions.name)
            .unwrap_or_else(|| id.clone()),
    }
}

/// 取插件声明的「设置界面」Surface id。
///
/// 只在插件命名空间有意义：从目录快照里找出该插件所有声明了
/// `settings_surface == true` 的 Surface，取第一个（id 升序保证稳定）。
/// 没有声明的插件返回 `None`。
fn plugin_settings_surface(
    namespace: &SettingNamespace,
    snapshot: &std::sync::Arc<flick_runtime::PluginsSnapshot>,
) -> Option<String> {
    let SettingNamespace::Plugin(id) = namespace else {
        return None;
    };
    snapshot
        .contributions(id)?
        .surfaces
        .iter()
        .filter(|surface| surface.settings_surface)
        .map(|surface| surface.id.clone())
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_settings::core_schema;

    /// 固定返回预设最近使用记录的测试用 UsageStore。
    struct FixedUsageStore {
        records: Vec<flick_domain::UsageRecord>,
    }

    impl UsageStore for FixedUsageStore {
        fn frecency_boost(&self, _action_id: &ActionId) -> f64 {
            0.0
        }
        fn record_use(&self, _action_id: &ActionId) {}
        fn recent(&self, limit: usize) -> Vec<flick_domain::UsageRecord> {
            self.records.iter().take(limit).cloned().collect()
        }
    }

    fn descriptor(
        id: &'static str,
        visibility: flick_domain::ActionVisibility,
    ) -> flick_domain::ActionDescriptor {
        let mut d = flick_domain::ActionDescriptor::new(
            ActionId::from_static(id),
            "标题",
            vec!["kw".into()],
            flick_domain::ConcurrencyPolicy::Parallel,
        );
        d.visibility = visibility;
        d
    }

    #[test]
    fn collect_recent_excludes_internal_actions() {
        use flick_domain::{ActionVisibility, PluginManifest, PluginProfile};
        let manifest = PluginManifest {
            id: "demo.plugin".to_string(),
            name: "Demo".to_string(),
            author: "Flick".to_string(),
            version: "0.0.0".to_string(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: Vec::new(),
            icon: None,
            profile: PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        };
        let public = descriptor("demo.plugin.v1.pub", ActionVisibility::Public);
        let internal = descriptor("demo.plugin.v1.int", ActionVisibility::Internal);
        let snapshot = flick_runtime::PluginsSnapshot::build(
            std::iter::once(&manifest),
            vec![
                ("demo.plugin", &public),
                ("demo.plugin", &internal),
            ]
            .into_iter(),
            std::iter::empty(),
            Vec::new(),
        );
        let store = FixedUsageStore {
            records: vec![
                flick_domain::UsageRecord {
                    action_id: ActionId::from_static("demo.plugin.v1.pub"),
                    item_id: String::new(),
                    handle: None,
                    title_override: None,
                    icon_override: None,
                    plugin_id_override: None,
                    plugin_name_override: None,
                    last_used_secs: 100,
                    count: 1,
                },
                flick_domain::UsageRecord {
                    action_id: ActionId::from_static("demo.plugin.v1.int"),
                    item_id: String::new(),
                    handle: None,
                    title_override: None,
                    icon_override: None,
                    plugin_id_override: None,
                    plugin_name_override: None,
                    last_used_secs: 90,
                    count: 1,
                },
            ],
        };
        let entries = collect_recent_entries(&store, &snapshot);
        assert_eq!(entries.len(), 1, "仅 Public 动作进入最近使用");
        assert_eq!(entries[0].action_id.as_str(), "demo.plugin.v1.pub");
    }

    /// 未落库时：非 Accelerator 项回填声明默认值，Accelerator 项保持为空。
    #[test]
    fn settings_page_entry_backfills_defaults_but_leaves_accelerator_empty() {
        let schema = core_schema();
        let snapshot = SettingSnapshot {
            namespace: schema.namespace.clone(),
            revision: 0,
            values: BTreeMap::new(),
        };
        let entry = settings_page_entry(&schema, snapshot, "通用".to_string(), None);
        // 非 Accelerator：未落库时回退声明默认值
        assert_eq!(
            entry.values.get("search.result_limit"),
            Some(&SettingValue::Integer(16))
        );
        assert_eq!(
            entry.values.get("theme.mode"),
            Some(&SettingValue::Enum("dark".to_string()))
        );
        // Accelerator：未配置时保持为空（页面显示空）
        assert!(!entry.values.contains_key("shortcut.toggle_search"));
    }

    /// 插件命名空间下，`plugin_settings_surface` 应返回声明了
    /// `settings_surface == true` 的 Surface id；Core 命名空间恒为 `None`。
    #[test]
    fn plugin_settings_surface_picks_declared_settings_surface() {
        use flick_domain::{PluginManifest, PluginProfile, SurfaceDescriptor};
        let manifest = PluginManifest {
            id: "demo.plugin".to_string(),
            name: "Demo".to_string(),
            author: "Flick".to_string(),
            version: "0.0.0".to_string(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: Vec::new(),
            icon: None,
            profile: PluginProfile::default(),
            permissions: Vec::new(),
            plugin_dependencies: Vec::new(),
            settings: Vec::new(),
            supported_os: Vec::new(),
            supported_architectures: Vec::new(),
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        };
        let settings_surface = SurfaceDescriptor {
            id: "demo.plugin.settings".into(),
            plugin_id: "demo.plugin".into(),
            title: "设置".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            searches: false,
            settings_surface: true,
        };
        let plain_surface = SurfaceDescriptor {
            id: "demo.plugin.panel".into(),
            plugin_id: "demo.plugin".into(),
            title: "面板".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            searches: false,
            settings_surface: false,
        };
        let snapshot = std::sync::Arc::new(flick_runtime::PluginsSnapshot::build(
            std::iter::once(&manifest),
            std::iter::empty(),
            std::iter::empty(),
            vec![
                ("demo.plugin".to_string(), plain_surface),
                ("demo.plugin".to_string(), settings_surface),
            ],
        ));

        let plugin_ns = SettingNamespace::Plugin("demo.plugin".to_string());
        assert_eq!(
            plugin_settings_surface(&plugin_ns, &snapshot),
            Some("demo.plugin.settings".to_string())
        );
        assert_eq!(
            plugin_settings_surface(&SettingNamespace::Core, &snapshot),
            None
        );
    }
}
