//! ActionRegistry — 存储与其处理器配对的 ActionDescriptors。

use flick_domain::{
    ActionDescriptor, ActionId, DependencyStatus, InputContext, InputType, PluginKind,
    PluginManifest, PluginProfile, RouteItem, SettingDecl, SettingKind, SettingValue,
};
use flick_plugin::{
    ActionHandler, ActionSpec, Plugin, PluginLifecycle, PluginRegistrationError, validate_manifest,
};
use flick_search::PluginIndex;
use flick_search::ProviderRegistry;
use flick_search::ProviderHandle;
use flick_search::rank::{RankCandidate, rank_candidates};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// 单次搜索最多返回多少条 action candidates（设计文档 §9 约束 8）。
pub const MAX_ACTION_RESULTS: usize = 100;

/// 单个插件因「插件名/关键词命中」而展开时，最多展示多少个动作。
/// 防止通用词/拼音碰撞时整块插件动作灌水淹没其他结果。
pub const MAX_PLUGIN_EXPANSION_RESULTS: usize = 8;

/// 由 provider id 派生的「是否启用」设置键。
///
/// 插件设置键是命名空间内的短 key，**不得包含 `.`**；而 provider id 通常形如
/// `flick.builtin.apps.provider`，因此把 `.` 替换为 `_`。注入声明与运行时读取
/// 必须共用此函数，保证键一致。
pub(crate) fn provider_enabled_key(provider_id: &str) -> String {
    format!("provider_enabled_{}", provider_id.replace('.', "_"))
}

/// 注册表中的一个条目：描述符 + 处理器 + 所属插件 id。
struct Entry {
    descriptor: ActionDescriptor,
    handler: Arc<dyn ActionHandler>,
    /// 所有动作都必须归属某个插件。
    plugin_id: String,
    /// 这个动作的实现在插件自己的进程里，宿主手里只有一个转发器。
    ///
    /// 注册表里存 `true` 而不是转发器本身：怎么把调用送过去（socket、序号、
    /// 超时）是宿主进程之间的事，`flick-runtime` 不该知道，也依赖不到。
    remote: bool,
}

/// 将 [`ActionId`] 映射到（[`ActionDescriptor`]，[`ActionHandler`]）。
///
/// 提供关键字搜索和前缀命令匹配。完整的
/// 注册表**绝不**暴露给调用方 — 只有 `find_by_id` 和
/// `search` 可用。
pub struct ActionRegistry {
    entries: HashMap<ActionId, Entry>,
    /// 插件索引（插件 id → manifest，仅含通过 `register_plugin` 注册的插件）。
    ///
    /// 由 `flick-search` 提供，内部用 `BTreeMap` 保证迭代顺序确定；
    /// 同时承担「插件」这一行的搜索结果能力。
    plugins: PluginIndex,
    /// 本注册表收编的搜索 Provider（随插件注册/注销，归属由注册时记录）。
    ///
    /// 放在这里而不是 `ActionRuntime`：`register_plugin` 是同步 `&mut self`
    /// 方法，拿不到 runtime 侧的字段；放在注册表里还能保证 Provider 与
    /// actions 的生命周期完全同步。
    providers: ProviderRegistry,
    /// 插件 id → 生命周期句柄（仅在有提供时记录）。
    lifecycles: HashMap<String, Arc<dyn PluginLifecycle>>,
    /// 插件 id → 该插件的依赖解析结果（由 `resolve_dependencies` 填充）。
    dependency_status: HashMap<String, Vec<DependencyStatus>>,
    /// 因必需依赖缺失而被判定不可用的插件 id。
    unavailable: HashSet<String>,
    /// 能力标识 → 提供方与处理器（Phase 5）。
    capabilities: HashMap<flick_domain::CapabilityId, CapabilityEntry>,
    /// 使用频率存储；未注入时所有动作 frecency 加成为 0。
    usage: Option<Arc<dyn flick_domain::UsageStore>>,
    /// 把动作调用转发给插件进程的入口（进程外插件的实现不在本进程）。
    ///
    /// `None` 表示这个运行时没有可拉起的插件进程（测试、嵌入场景），此时清单里
    /// 声明了却没在本进程实现的动作不予注册——注册了也只会每次都报「不认识」。
    remote_handler: Option<Arc<dyn ActionForwarder>>,
}

/// 把一次动作调用送到插件自己的进程里。
///
/// 注册表不关心怎么送（socket、序号、超时都归宿主），只把这几个数交出去：
/// 哪个插件、哪个动作、输入是什么、结果往回写在哪儿。
#[async_trait::async_trait]
pub trait ActionForwarder: Send + Sync {
    /// 执行一次远端动作。
    ///
    /// 实现应当**等**插件把结果送回来再返回；调用方（运行时）已经用截止时间
    /// 和取消令牌包住了这次 await，不必自己再加一层超时。
    async fn forward(
        &self,
        plugin_id: &str,
        action_id: ActionId,
        input: flick_plugin::ActionInput,
        cancellation: Arc<dyn flick_plugin::Cancellation>,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError>;
}

/// 注册表里「转发项」的处理器：把调用原样交给 [`ActionForwarder`]。
struct RemoteAction {
    plugin_id: String,
    action_id: ActionId,
    forwarder: Arc<dyn ActionForwarder>,
}

#[async_trait::async_trait]
impl ActionHandler for RemoteAction {
    async fn invoke(
        &self,
        request: flick_plugin::ActionRequest,
        ctx: flick_plugin::PluginContext,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError> {
        self.forwarder
            .forward(
                &self.plugin_id,
                self.action_id.clone(),
                // 输入已经按 `input_matchers` 归一化过了，这里原样送过去：
                // 插件那边的处理器看到的就是这个进程里的处理器本该看到的。
                request.input,
                ctx.cancellation.clone(),
            )
            .await
    }
}

/// 一条能力注册记录。
#[derive(Clone)]
pub struct CapabilityEntry {
    /// 能力声明。
    pub descriptor: flick_domain::CapabilityDescriptor,
    /// 提供方插件 id。
    pub provider_plugin_id: String,
    /// 执行处理器。
    pub handler: Arc<dyn flick_plugin::CapabilityHandler>,
}

impl ActionRegistry {
    /// 创建一个空的注册表。
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            plugins: PluginIndex::new(),
            providers: ProviderRegistry::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
            remote_handler: None,
        }
    }

    /// 注入「把调用送进插件进程」的入口。
    ///
    /// 必须在注册进程外插件**之前**调用：动作清单在这一刻被展开成注册项，
    /// 之后再换转发器也不会回头补。
    pub fn set_remote_handler(&mut self, forwarder: Arc<dyn ActionForwarder>) {
        self.remote_handler = Some(forwarder);
    }

    /// 注入使用频率存储（由 Application 层提供）。
    pub fn set_usage_store(&mut self, store: Arc<dyn flick_domain::UsageStore>) {
        self.usage = Some(store);
    }

    /// 将一个动作挂到指定插件下（测试与嵌入场景用）。
    ///
    /// 若该插件尚未通过 [`Self::register_plugin`] 注册，会创建一个最小的
    /// manifest，保证动作始终有插件归属。已存在相同 [`ActionId`] 时替换。
    pub fn register_action(
        &mut self,
        plugin_id: String,
        descriptor: ActionDescriptor,
        handler: Arc<dyn ActionHandler>,
    ) {
        if self.plugins.get(&plugin_id).is_none() {
            self.plugins.insert(minimal_manifest(&plugin_id));
        }
        let id = descriptor.id.clone();
        self.entries.insert(
            id,
            Entry {
                descriptor,
                handler,
                plugin_id,
                remote: false,
            },
        );
    }

    /// 注册一个插件提供的全部动作，并做命名空间/冲突/元数据校验。
    ///
    /// 校验全部通过后才写入，避免半写入状态。
    ///
    /// 静态规则委托给 [`flick_plugin::validate_manifest`]；`ActionId`
    /// 冲突需要注册表状态，在这里单独校验。
    pub fn register_plugin_with_kind(
        &mut self,
        plugin: &dyn Plugin,
        kind: PluginKind,
    ) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, kind, Vec::new())
    }

    /// 注册插件的完整入口：`plugin` 给出契约层能表达的那部分，
    /// `providers` 是宿主侧扩展 trait 取出的动态搜索来源。
    ///
    /// 拆成两个参数而不是在 `&dyn Plugin` 上再挂方法，是因为契约层不能引用
    /// `SearchProvider`——它的签名带 `InputContext` 与 `SearchResult`。
    pub fn register_plugin_with_providers(
        &mut self,
        plugin: &dyn Plugin,
        kind: PluginKind,
        providers: Vec<Arc<dyn flick_domain::SearchProvider>>,
    ) -> Result<(), PluginRegistrationError> {
        let mut manifest = plugin.manifest();
        // 内置插件统一标记为 `BuiltInRust`，外部插件由宿主强制标记为 `ExtRust`。
        manifest.kind = kind;
        let lifecycle = plugin.lifecycle();
        let actions = self.actions_for(plugin, &manifest.actions);

        // 为每个 provider 注入一条启用的设置声明（供设置页展示与 ConfigSnapshot 读取）。
        for provider in &providers {
            let desc = provider.descriptor();
            let key = provider_enabled_key(&desc.id);
            if !manifest.settings.iter().any(|d| d.key == key) {
                manifest.settings.push(SettingDecl {
                    key,
                    renamed_from: None,
                    label: format!("启用 {}", desc.title),
                    description: "关闭后该搜索来源不再参与搜索。".to_string(),
                    kind: SettingKind::Bool,
                    default: Some(SettingValue::Bool(desc.enabled_by_default)),
                    secret: false,
                    unit: None,
                });
            }
        }

        // 1. 纯静态校验（不依赖其它插件信息）。
        validate_manifest(&manifest, &actions)?;
        // 2. 插件 id 必须全局唯一。同名插件静默覆盖会让先前注册的 Action
        //    继续指向新的 manifest，产生难以解释的半覆盖状态。
        if self.plugins.get(&manifest.id).is_some() {
            return Err(PluginRegistrationError::PluginIdCollision {
                plugin_id: manifest.id.clone(),
            });
        }
        // 3. 需要注册表状态的规则：ActionId 冲突。
        for spec in &actions {
            if self.entries.contains_key(&spec.descriptor.id) {
                return Err(PluginRegistrationError::IdCollision {
                    action_id: spec.descriptor.id.as_str().to_string(),
                    plugin_id: None,
                });
            }
        }
        // 3. Provider 预检：id 全局唯一。任何一个冲突都整体拒绝，避免半注册状态；
        //    同一插件在同一次返回里重复声明也算冲突。
        let mut seen_provider_ids: HashSet<&str> = HashSet::new();
        for provider in &providers {
            let provider_id = provider.descriptor().id.as_str();
            if self.providers.contains(provider_id) || !seen_provider_ids.insert(provider_id) {
                return Err(PluginRegistrationError::InvalidManifest {
                    reason: format!("provider id already registered: {provider_id}"),
                });
            }
        }
        // 4. Provider 落盘。归属取自 manifest.id：这是宿主唯一一次信任插件自述的归属。
        //    放在写 entries 之前，保证它是最后一个可能失败的步骤。
        for provider in providers {
            self.providers
                .register(&manifest.id, provider)
                .map_err(|reason| PluginRegistrationError::InvalidManifest { reason })?;
        }
        // 5. 全量校验通过，写入。
        for spec in actions {
            self.entries.insert(
                spec.descriptor.id.clone(),
                Entry {
                    descriptor: spec.descriptor,
                    handler: spec.handler,
                    plugin_id: manifest.id.clone(),
                    remote: spec.remote,
                },
            );
        }
        if let Some(lifecycle) = lifecycle {
            self.lifecycles.insert(manifest.id.clone(), lifecycle);
        }
        for capability in plugin.capabilities() {
            self.capabilities.insert(
                capability.descriptor.id.clone(),
                CapabilityEntry {
                    descriptor: capability.descriptor,
                    provider_plugin_id: manifest.id.clone(),
                    handler: capability.handler,
                },
            );
        }
        self.plugins.insert(manifest);
        Ok(())
    }

    /// 这次注册该收哪些动作。
    ///
    /// 进程内插件的动作由 `Plugin::actions` 交出（处理器能在本进程调）；进程外
    /// 插件住自己的进程里，`actions()` 往往返回空，实现只写在随包分发的
    /// `manifest.toml` 里。两者合并：清单里有、`actions()` 没给的，补一个转发项
    /// —— 不补的话它在注册表里根本不存在，搜索框搜不到、快捷键也绑不上。
    fn actions_for(&self, plugin: &dyn Plugin, declared: &[ActionDescriptor]) -> Vec<ActionSpec> {
        let mut specs = plugin.actions();
        for declared in declared {
            if specs.iter().any(|spec| spec.descriptor.id == declared.id) {
                continue;
            }
            let Some(forwarder) = self.remote_handler.clone() else {
                continue;
            };
            specs.push(ActionSpec::remote(
                declared.clone(),
                Arc::new(RemoteAction {
                    plugin_id: plugin.manifest().id,
                    action_id: declared.id.clone(),
                    forwarder,
                }) as Arc<dyn ActionHandler>,
            ));
        }
        specs
    }

    /// 补注册清单里声明、却在本进程没有实现的动作。
    ///
    /// 拉进程的入口往往比注册晚：`register_sub_process_plugins` 只读清单，那时
    /// 还不知道拿什么去发 IPC。等入口就绪后再回来补齐——只补缺的，`actions()`
    /// 已经在注册时交过的动作一律不碰（它们的实现在本进程，转发过去反而慢）。
    ///
    /// 返回补了几条。调用方据此知道「这个插件的动作现在能点了」。
    pub fn attach_remote_actions(&mut self, plugin_id: &str) -> usize {
        let Some(forwarder) = self.remote_handler.clone() else {
            return 0;
        };
        let Some(manifest) = self.plugins.get(plugin_id) else {
            return 0;
        };
        let declared: Vec<ActionDescriptor> = manifest
            .actions
            .iter()
            .filter(|declared| !self.entries.contains_key(&declared.id))
            .cloned()
            .collect();
        let mut added = 0;
        for declared in declared {
            let id = declared.id.clone();
            self.entries.insert(
                id,
                Entry {
                    descriptor: declared.clone(),
                    handler: Arc::new(RemoteAction {
                        plugin_id: plugin_id.to_string(),
                        action_id: declared.id,
                        forwarder: Arc::clone(&forwarder),
                    }),
                    plugin_id: plugin_id.to_string(),
                    remote: true,
                },
            );
            added += 1;
        }
        added
    }

    /// 注册内置插件：统一标记为 `BuiltInRust`。
    pub fn register_plugin(&mut self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, PluginKind::BuiltInRust, Vec::new())
    }

    /// 解析所有已注册插件的依赖关系，并把结果应用到注册表。
    ///
    /// 必需依赖（含传递）不满足的插件会被标记为不可用：其动作、
    /// 生命周期句柄与能力一并移除，manifest 保留以便诊断区分
    /// 「未安装」与「依赖不满足」。
    ///
    /// 返回全部 `DependencyMissing` 错误，不短路。幂等。
    pub fn resolve_dependencies(&mut self) -> Vec<PluginRegistrationError> {
        let resolution = flick_plugin::resolve_dependencies(self.plugins.as_map());
        for plugin_id in &resolution.unavailable {
            self.entries
                .retain(|_, entry| entry.plugin_id != *plugin_id);
            self.lifecycles.remove(plugin_id);
            self.capabilities
                .retain(|_, entry| entry.provider_plugin_id != *plugin_id);
            // Provider 与 actions 同步失效：归属按注册时记录的 owner 匹配。
            self.providers.unregister_plugin(plugin_id);
        }
        self.dependency_status = resolution.statuses;
        self.unavailable = resolution.unavailable;
        resolution.errors
    }

    /// 某插件是否因依赖缺失被判定不可用。
    pub fn is_unavailable(&self, plugin_id: &str) -> bool {
        self.unavailable.contains(plugin_id)
    }

    /// 查找一条能力注册记录。
    pub fn capability(&self, id: &flick_domain::CapabilityId) -> Option<&CapabilityEntry> {
        self.capabilities.get(id)
    }

    /// 某个插件声明的某条能力依赖（未声明则 `None`）。
    pub fn capability_dependency(
        &self,
        caller_plugin_id: &str,
        id: &flick_domain::CapabilityId,
    ) -> Option<&flick_domain::CapabilityDependency> {
        self.plugins
            .get(caller_plugin_id)?
            .capability_dependencies
            .iter()
            .find(|dependency| &dependency.id == id)
    }

    /// 返回某插件声明的每条依赖的解析状态；未注册或没有依赖时返回空。
    pub fn dependency_status(&self, plugin_id: &str) -> Vec<DependencyStatus> {
        self.dependency_status
            .get(plugin_id)
            .cloned()
            .unwrap_or_default()
    }

    /// 返回所有已注册插件 id（索引键天然升序）。
    pub fn plugin_ids(&self) -> Vec<String> {
        self.plugins.keys().cloned().collect()
    }

    /// 返回已注册插件的生命周期句柄（含插件 id，用于启动时统一 activate）。
    pub fn plugin_lifecycles(&self) -> Vec<(String, Arc<dyn PluginLifecycle>)> {
        self.lifecycles
            .iter()
            .map(|(id, lifecycle)| (id.clone(), Arc::clone(lifecycle)))
            .collect()
    }

    /// 按 id 查找单个动作。
    pub fn find_by_id(
        &self,
        id: &ActionId,
    ) -> Option<(&ActionDescriptor, &Arc<dyn ActionHandler>)> {
        self.entries.get(id).map(|e| (&e.descriptor, &e.handler))
    }

    /// 返回某动作的可见性；未注册返回 `None`。
    pub fn action_visibility(
        &self,
        action_id: &ActionId,
    ) -> Option<flick_domain::ActionVisibility> {
        self.entries.get(action_id).map(|e| e.descriptor.visibility)
    }

    /// 本次查询应参与的 Provider（按 id 升序，保证确定性）。
    ///
    /// 连同归属插件 id 返回，调用方据此取每个插件的设置快照。
    pub fn providers_for_query(&self, context: &InputContext) -> Vec<ProviderHandle> {
        self.providers.for_query(context)
    }

    /// 生成插件目录快照，供插件页动作读取单个插件的贡献。
    pub fn catalog_snapshot(
        &self,
        surfaces: Vec<(String, flick_domain::SurfaceDescriptor)>,
    ) -> std::sync::Arc<crate::catalog::CatalogSnapshot> {
        let actions = self
            .entries
            .iter()
            .map(|(_, entry)| (entry.plugin_id.as_str(), &entry.descriptor));
        std::sync::Arc::new(crate::catalog::CatalogSnapshot::build(
            self.plugins.iter().map(|(_, manifest)| manifest),
            actions,
            self.providers.descriptors().into_iter(),
            surfaces,
        ))
    }

    /// 取全部已注册插件的 manifest（按插件 id 升序），供快照与设置注册使用。
    pub fn plugin_manifests(&self) -> Vec<PluginManifest> {
        self.plugins
            .iter()
            .map(|(_, manifest)| manifest.clone())
            .collect()
    }

    /// 按插件 id 返回 manifest；用于宿主回填展示信息。
    pub fn manifest(&self, plugin_id: &str) -> Option<&PluginManifest> {
        self.plugins.get(plugin_id)
    }

    /// 返回给定动作所属插件的 id；所有动作都有归属。
    pub fn plugin_id_for_action(&self, id: &ActionId) -> Option<&str> {
        self.entries.get(id).map(|entry| entry.plugin_id.as_str())
    }

    /// 这个动作的实现在插件自己的进程里吗。
    ///
    /// 存储、设置、路径这些一律由宿主管理、只有一份，跟动作在哪个进程里跑
    /// 没有关系——进程外插件照样读写宿主那个库，只是经 IPC 而已。
    ///
    /// 宿主手上这个 `ctx` 只给**转发**用（送输入、听撤销），真正的上下文由
    /// 插件进程自己拼。所以两边描述的是同一份宿主资源，不是各存一份。
    pub fn is_remote_action(&self, id: &ActionId) -> bool {
        self.entries.get(id).is_some_and(|entry| entry.remote)
    }

    /// 返回持有给定动作的插件 manifest。
    pub fn plugin_for_action(&self, id: &ActionId) -> Option<&PluginManifest> {
        self.plugins.get(self.plugin_id_for_action(id)?)
    }

    /// 返回所有 Public、输入匹配且显式 `search_invocable` 的 [`ActionId`]。
    ///
    /// 这些动作允许在搜索阶段被调用（必须只读、无副作用）：结果为
    /// `ActionOutcome::Data` 时由运行时归一化为执行项。
    pub fn search_invocable_actions(&self) -> Vec<ActionId> {
        self.entries
            .values()
            .filter(|entry| {
                let d = &entry.descriptor;
                d.visibility == flick_domain::ActionVisibility::Public && d.search_invocable
            })
            .map(|entry| entry.descriptor.id.clone())
            .collect()
    }

    /// 返回接受当前输入上下文的 `search_invocable` 动作。
    ///
    /// 与 [`Self::search_invocable_actions`] 的区别：按每个描述符的
    /// `input_matchers` 用 [`flick_search::match_input_with_plugin`]（带入所属插件）
    /// 过滤，只有真正接受该输入（或由插件名/关键词展开召回）的动作才会进入搜索阶段执行。
    pub fn search_invocable_for_input(&self, context: &InputContext) -> Vec<ActionId> {
        let mut ids: Vec<ActionId> = self
            .entries
            .values()
            .filter(|entry| {
                let d = &entry.descriptor;
                d.visibility == flick_domain::ActionVisibility::Public
                    && d.search_invocable
                    && (d.input_matchers.is_empty()
                        || flick_search::match_input_with_plugin(
                            d,
                            self.plugins.get(&entry.plugin_id),
                            context,
                        )
                        .is_some())
            })
            .map(|entry| entry.descriptor.id.clone())
            .collect();
        ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        ids
    }

    /// 搜索匹配的动作。
    ///
    /// 当前过渡实现只做关键词召回：将查询词元与每个描述符的关键字
    /// 进行不区分大小写比较。前缀命令匹配将随输入搜索/路由重构另行设计。
    ///
    /// 结果按分数降序排列。
    pub fn search(&self, query: &str, _input_kind: InputType) -> Vec<RouteItem> {
        let query_trimmed = query.trim();
        if query_trimmed.is_empty() {
            return Vec::new();
        }

        let query_lower = query_trimmed.to_ascii_lowercase();
        let tokens: Vec<&str> = query_lower.split_whitespace().collect();
        let mut results: Vec<RouteItem> = Vec::new();

        for entry in self.entries.values() {
            let kw_lower: Vec<String> = entry
                .descriptor
                .keywords
                .iter()
                .map(|k| k.to_ascii_lowercase())
                .collect();

            let mut matched = 0usize;
            for token in &tokens {
                if kw_lower.iter().any(|kw| kw.contains(token)) {
                    matched += 1;
                }
            }

            if matched > 0 {
                let score = matched as f64 / tokens.len() as f64;
                results.push(RouteItem::action(
                    entry.descriptor.id.clone(),
                    entry.descriptor.title.clone(),
                    score,
                ));
            }
        }

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(MAX_ACTION_RESULTS);
        results
    }

    /// 按完整输入上下文搜索候选。
    ///
    /// 与旧的 [`Self::search`] 不同，这里会应用 `visibility`、
    /// `supported_inputs`、`file_extensions` 过滤，并使用分层匹配和
    /// 确定性排序。为避免 `HashMap` 迭代顺序影响结果，先用
    /// `(plugin_id, action_id)` 建立稳定的候选顺序。
    pub fn search_input(&self, context: &InputContext) -> Vec<RouteItem> {
        if context.raw_text.trim().is_empty() {
            return Vec::new();
        }

        let mut entries: Vec<(&ActionId, &Entry)> = self.entries.iter().collect();
        entries.sort_by(|(left_id, left), (right_id, right)| {
            left.plugin_id
                .cmp(&right.plugin_id)
                .then_with(|| left_id.as_str().cmp(right_id.as_str()))
        });

        // 只负责收集候选与使用频率加成，排序规则在 flick-search 里。
        let candidates: Vec<RankCandidate<'_>> = entries
            .into_iter()
            .map(|(_, entry)| RankCandidate {
                descriptor: &entry.descriptor,
                plugin: self.plugins.get(&entry.plugin_id),
                // frecency 加成（未注入存储时为 0），封顶 180（设计文档 §4.6）。
                frecency_boost: self
                    .usage
                    .as_ref()
                    .map(|store| store.frecency_boost(&entry.descriptor.id))
                    .unwrap_or(0.0),
            })
            .collect();

        // 每个插件因「插件名/关键词命中」展开的动作数计数，用于封顶。
        let mut plugin_expansion_count: HashMap<&str, usize> = HashMap::new();

        rank_candidates(&candidates, context)
            .into_iter()
            .take(MAX_ACTION_RESULTS)
            .filter_map(|ranked| {
                // 插件展开行按「所属插件」封顶；动作自身命中/类型匹配不受限。
                if ranked.entry.kind == flick_search::EntryKind::PluginKeyword {
                    let plugin_key = self
                        .entries
                        .get(&ranked.descriptor.id)
                        .map(|e| e.plugin_id.as_str())
                        .unwrap_or("");
                    let count = plugin_expansion_count.entry(plugin_key).or_insert(0);
                    if *count >= MAX_PLUGIN_EXPANSION_RESULTS {
                        return None;
                    }
                    *count += 1;
                }
                let mut item = RouteItem::action(
                    ranked.descriptor.id.clone(),
                    ranked.descriptor.title.clone(),
                    ranked.score,
                );
                item.title = ranked.entry.label.clone();
                item.group_kind = match ranked.entry.kind {
                    flick_search::EntryKind::Keyword | flick_search::EntryKind::PluginKeyword => {
                        flick_domain::ResultGroupKind::Keyword
                    }
                    flick_search::EntryKind::InputType => flick_domain::ResultGroupKind::InputType,
                };
                item.facet = ranked.facet;
                item.matched_field = Some(ranked.matched_field);
                item.matched_range = ranked.matched_range;
                Some(item)
            })
            .collect()
    }
}

impl Default for ActionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// `register_action` 用的最小 manifest：只保证动作有插件归属。
fn minimal_manifest(plugin_id: &str) -> PluginManifest {
    PluginManifest {
        id: plugin_id.to_string(),
        name: plugin_id.to_string(),
        author: "Flick".into(),
        version: "0.0.0".into(),
        kind: PluginKind::BuiltInRust,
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{ActionDescriptor, ActionId, ConcurrencyPolicy};
    use flick_plugin::ActionSpec;

    /// 用于测试的空操作处理器。
    struct NoopHandler;

    #[async_trait::async_trait]
    impl ActionHandler for NoopHandler {
        async fn invoke(
            &self,
            _req: flick_domain::ActionRequest,
            _ctx: flick_domain::PluginContext,
        ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
            Ok(flick_domain::ActionOutcome::Notice {
                message: "noop".into(),
            })
        }
    }

    fn echo_descriptor() -> ActionDescriptor {
        ActionDescriptor::new(
            ActionId::from_static("flick.builtin.echo.v1.echo"),
            "Echo",
            vec!["echo".into(), "repeat".into()],
            ConcurrencyPolicy::Parallel,
        )
    }

    fn notes_descriptor() -> ActionDescriptor {
        ActionDescriptor::new(
            ActionId::from_static("flick.builtin.notes.v1.search"),
            "Search Notes",
            vec!["note".into(), "notes".into(), "search".into()],
            ConcurrencyPolicy::Parallel,
        )
    }

    /// 固定返回值的 frecency 存储，用于验证加成参与排序。
    struct FixedUsage {
        boost: f64,
        target: &'static str,
    }

    impl flick_domain::UsageStore for FixedUsage {
        fn frecency_boost(&self, action_id: &ActionId) -> f64 {
            if action_id.as_str() == self.target {
                self.boost
            } else {
                0.0
            }
        }

        fn record_use(&self, _action_id: &ActionId) {}
    }

    /// frecency 加成应被计入总分并影响排序。
    #[test]
    fn frecency_boost_affects_ordering() {
        let mut reg = ActionRegistry::new();
        // 两个标题长度不同（短标题原本排前面），用加成把长标题顶上去。
        let mut short = ActionDescriptor::new(
            ActionId::from_static("demo.short"),
            "Demo A",
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        );
        short.input_matchers = vec![flick_domain::InputMatcher::Over {
            label: "Demo A".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        reg.register_action("flick.test".into(), short, Arc::new(NoopHandler));
        let mut long = ActionDescriptor::new(
            ActionId::from_static("demo.long"),
            "Demo B",
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        );
        long.input_matchers = vec![flick_domain::InputMatcher::Over {
            label: "Demo B".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        reg.register_action("flick.test".into(), long, Arc::new(NoopHandler));

        let plain = reg.search_input(&text_context("demo"));
        assert_eq!(
            plain[0].action_id.as_str(),
            "demo.long",
            "同分时按候选顺序先排"
        );

        reg.set_usage_store(Arc::new(FixedUsage {
            boost: 120.0,
            target: "demo.short",
        }));
        let boosted = reg.search_input(&text_context("demo"));
        assert_eq!(
            boosted[0].action_id.as_str(),
            "demo.short",
            "frecency 加成应把常用动作顶到前面"
        );
        assert!(boosted[0].score > plain[0].score);
    }

    #[test]
    fn find_by_id_returns_registered_action() {
        let mut reg = ActionRegistry::new();
        let desc = echo_descriptor();
        let id = desc.id.clone();
        reg.register_action("flick.test".into(), desc, Arc::new(NoopHandler));
        assert!(reg.find_by_id(&id).is_some());
    }

    #[test]
    fn find_by_id_returns_none_for_unknown() {
        let reg = ActionRegistry::new();
        assert!(reg.find_by_id(&ActionId::from_static("unknown")).is_none());
    }

    #[test]
    fn keyword_matches_query_tokens() {
        let mut reg = ActionRegistry::new();
        reg.register_action(
            "flick.test".into(),
            echo_descriptor(),
            Arc::new(NoopHandler),
        );

        // "echo hello" 应当匹配
        let results = reg.search("echo hello", InputType::PlainText);
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].action_id,
            ActionId::from_static("flick.builtin.echo.v1.echo")
        );

        // "echohello" 不含关键词 "echo"（关键词方向是 kw.contains(token)）
        let results = reg.search("echohello", InputType::PlainText);
        assert!(
            results.is_empty(),
            "echohello should not match echo keyword"
        );
    }

    #[test]
    fn keyword_match_works() {
        let mut reg = ActionRegistry::new();
        reg.register_action(
            "flick.test".into(),
            notes_descriptor(),
            Arc::new(NoopHandler),
        );

        let results = reg.search("notes", InputType::PlainText);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn empty_query_returns_empty() {
        let mut reg = ActionRegistry::new();
        reg.register_action(
            "flick.test".into(),
            echo_descriptor(),
            Arc::new(NoopHandler),
        );
        assert!(reg.search("", InputType::PlainText).is_empty());
        assert!(reg.search("   ", InputType::PlainText).is_empty());
    }

    fn text_context(text: &str) -> flick_domain::InputContext {
        flick_domain::InputContext::from_snapshot(
            flick_domain::QueryGeneration::INITIAL,
            &flick_domain::SearchInputSnapshot::text(text, flick_domain::InputSource::Manual),
        )
    }

    #[test]
    fn search_input_uses_title_match_and_reports_field() {
        let mut reg = ActionRegistry::new();
        reg.register_action(
            "flick.test".into(),
            echo_descriptor(),
            Arc::new(NoopHandler),
        );

        let results = reg.search_input(&text_context("echo"));
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].matched_field,
            Some(flick_domain::MatchField::Name)
        );
        assert!(results[0].score >= 800.0);
    }

    #[test]
    fn search_input_filters_internal_and_supported_inputs() {
        let mut internal = echo_descriptor();
        internal.visibility = flick_domain::ActionVisibility::Internal;
        let mut url_only = notes_descriptor();
        url_only.title = "https://example.com".into();
        url_only.keywords = vec!["example".into()];
        url_only.input_matchers = vec![flick_domain::InputMatcher::Regex {
            label: "网址".into(),
            pattern: "^https?://".into(),
            min_length: None,
            max_length: None,
        }];

        let mut reg = ActionRegistry::new();
        reg.register_action("flick.test".into(), internal, Arc::new(NoopHandler));
        reg.register_action("flick.test".into(), url_only, Arc::new(NoopHandler));

        assert!(reg.search_input(&text_context("echo")).is_empty());
        assert!(reg.search_input(&text_context("notes")).is_empty());
        // URL facet 存在时才允许 url-only 动作进入。
        assert_eq!(
            reg.search_input(&text_context("https://example.com")).len(),
            1
        );
    }

    #[test]
    fn search_input_filters_file_extensions() {
        let mut descriptor = echo_descriptor();
        descriptor.title = "main".into();
        descriptor.keywords = vec!["main".into()];
        descriptor.input_matchers = vec![flick_domain::InputMatcher::Files {
            label: "Rust 文件".into(),
            file_type: Some(flick_domain::FileMatchType::File),
            extensions: vec!["rs".into()],
            match_pattern: None,
            min_length: None,
            max_length: None,
        }];

        let file = flick_domain::FileInput {
            uri: "file:///tmp/main.rs".into(),
            display_name: "main.rs".into(),
            extension: Some("rs".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        let mut reg = ActionRegistry::new();
        reg.register_action("flick.test".into(), descriptor, Arc::new(NoopHandler));
        let context = flick_domain::InputContext::from_snapshot(
            flick_domain::QueryGeneration::INITIAL,
            &flick_domain::SearchInputSnapshot {
                kind: flick_domain::UiInputKind::Files,
                source: flick_domain::InputSource::DragDrop,
                text: "main".into(),
                files: vec![file],
                image: None,
            },
        );
        assert_eq!(reg.search_input(&context).len(), 1);
    }

    #[test]
    fn search_input_plugin_keyword_expands_public_actions() {
        let manifest = PluginManifest {
            id: "demo.plugin".into(),
            name: "Demo".into(),
            author: "Demo".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: vec!["demo".into()],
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
        };
        let mk = |id: &'static str, title: &str| {
            let mut d = ActionDescriptor::new(
                ActionId::from_static(id),
                title,
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            );
            d.input_matchers = vec![flick_domain::InputMatcher::Over {
                label: title.into(),
                exclude: None,
                min_length: None,
                max_length: None,
            }];
            d
        };
        let mut entries = HashMap::new();
        for d in [
            mk("demo.plugin.v1.run", "Run"),
            mk("demo.plugin.v1.stop", "Stop"),
        ] {
            entries.insert(
                d.id.clone(),
                Entry {
                    descriptor: d,
                    handler: Arc::new(NoopHandler),
                    plugin_id: "demo.plugin".into(),
                    remote: false,
                },
            );
        }
        // 另一个插件的动作，不应被 demo 的关键词展开。
        let other = mk("other.plugin.v1.do", "Other");
        entries.insert(
            other.id.clone(),
            Entry {
                descriptor: other,
                handler: Arc::new(NoopHandler),
                plugin_id: "other.plugin".into(),
                remote: false,
            },
        );
        let mut plugins = PluginIndex::new();
        plugins.insert(manifest);
        let reg = ActionRegistry {
            entries,
            plugins,
            providers: ProviderRegistry::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
            remote_handler: None,
        };

        let results = reg.search_input(&text_context("demo"));
        let titles: Vec<&str> = results.iter().map(|r| r.title.as_str()).collect();
        // 命中插件关键词 demo → 展开该插件下两个公开动作，且不含其他插件的动作。
        assert_eq!(results.len(), 2, "got {titles:?}");
        assert!(titles.contains(&"Run"));
        assert!(titles.contains(&"Stop"));
        assert!(!titles.contains(&"Other"));
    }

    #[test]
    fn own_keyword_outranks_plugin_keyword() {
        // 插件关键词 "demo"；动作 A 自身关键词 "demo"，动作 B 仅靠插件展开。
        let manifest = PluginManifest {
            id: "demo.plugin".into(),
            name: "Demo".into(),
            author: "Demo".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: vec!["demo".into()],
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
        };
        let dir = |id: &'static str, title: &str, keywords: Vec<&str>| {
            let mut d = ActionDescriptor::new(
                ActionId::from_static(id),
                title,
                keywords.into_iter().map(String::from).collect(),
                ConcurrencyPolicy::Parallel,
            );
            d.input_matchers = vec![flick_domain::InputMatcher::Over {
                label: title.into(),
                exclude: None,
                min_length: None,
                max_length: None,
            }];
            d
        };
        let mut entries = HashMap::new();
        for d in [
            dir("demo.plugin.v1.own", "Own", vec!["demo"]),
            dir("demo.plugin.v1.other", "Derived", vec!["zzz"]),
        ] {
            entries.insert(
                d.id.clone(),
                Entry {
                    descriptor: d,
                    handler: Arc::new(NoopHandler),
                    plugin_id: "demo.plugin".into(),
                    remote: false,
                },
            );
        }
        let mut plugins = PluginIndex::new();
        plugins.insert(manifest);
        let reg = ActionRegistry {
            entries,
            plugins,
            providers: ProviderRegistry::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
            remote_handler: None,
        };
        let results = reg.search_input(&text_context("demo"));
        assert_eq!(results.len(), 2);
        // 自身关键词命中（Own）排第一，插件展开（Derived）排后。
        assert_eq!(results[0].title, "Own");
    }

    /// 构造一个最小 manifest 的辅助。
    fn demo_manifest(id: &str, name: &str, keywords: &[&str]) -> PluginManifest {
        PluginManifest {
            id: id.into(),
            name: name.into(),
            author: "Demo".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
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

    /// 构造一个只靠 Over matcher 命中、自身关键词不命中 demo 的动作。
    fn over_action(id: &'static str, title: &str) -> ActionDescriptor {
        let mut d = ActionDescriptor::new(
            ActionId::from_static(id),
            title,
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        );
        d.input_matchers = vec![flick_domain::InputMatcher::Over {
            label: title.into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        d
    }

    #[test]
    fn plugin_expansion_is_capped_at_eight_actions() {
        // 一个插件注册 12 个动作，全部靠插件关键词 "demo" 展开。
        let manifest = demo_manifest("demo.plugin", "Demo", &["demo"]);
        let mut entries = HashMap::new();
        let ids: [&'static str; 12] = [
            "demo.plugin.v1.a01",
            "demo.plugin.v1.a02",
            "demo.plugin.v1.a03",
            "demo.plugin.v1.a04",
            "demo.plugin.v1.a05",
            "demo.plugin.v1.a06",
            "demo.plugin.v1.a07",
            "demo.plugin.v1.a08",
            "demo.plugin.v1.a09",
            "demo.plugin.v1.a10",
            "demo.plugin.v1.a11",
            "demo.plugin.v1.a12",
        ];
        for (i, id) in ids.iter().enumerate() {
            let d = over_action(id, &format!("Act{i}"));
            entries.insert(
                d.id.clone(),
                Entry {
                    descriptor: d,
                    handler: Arc::new(NoopHandler),
                    plugin_id: "demo.plugin".into(),
                    remote: false,
                },
            );
        }
        let mut plugins = PluginIndex::new();
        plugins.insert(manifest);
        let reg = ActionRegistry {
            entries,
            plugins,
            providers: ProviderRegistry::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
            remote_handler: None,
        };
        let results = reg.search_input(&text_context("demo"));
        assert_eq!(
            results.len(),
            MAX_PLUGIN_EXPANSION_RESULTS,
            "插件展开应封顶 8，实际 {}",
            results.len()
        );
    }

    #[test]
    fn input_type_outranks_plugin_keyword_expansion() {
        // demo 插件一个动作靠插件关键词 "demo" 展开；另一个独立插件（关键词不命中 demo）
        // 的一个动作靠类型匹配（Over matcher）入口。类型匹配应排在插件展开之前。
        let demo = demo_manifest("demo.plugin", "Demo", &["demo"]);
        let mut other = demo_manifest("other.plugin", "Other", &["notdemo"]);
        // typed 的 title/keywords 都不含 demo；靠描述字段命中取得评分（id 已不参与
        // 文本匹配），入口仍是 Over 类型匹配 → InputType。
        other.profile.description = "demo helper".into();
        let expanded = over_action("demo.plugin.v1.expanded", "Expanded");
        // typed 的 title/keywords 都不含 demo，靠描述弱字段命中；入口走 Over 类型匹配。
        let typed = over_action("other.plugin.v1.demoThing", "Typed");
        let mut entries = HashMap::new();
        entries.insert(
            expanded.id.clone(),
            Entry {
                descriptor: expanded,
                handler: Arc::new(NoopHandler),
                plugin_id: "demo.plugin".into(),
                remote: false,
            },
        );
        entries.insert(
            typed.id.clone(),
            Entry {
                descriptor: typed,
                handler: Arc::new(NoopHandler),
                plugin_id: "other.plugin".into(),
                remote: false,
            },
        );
        let mut plugins = PluginIndex::new();
        plugins.insert(demo);
        plugins.insert(other);
        let reg = ActionRegistry {
            entries,
            plugins,
            providers: ProviderRegistry::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
            remote_handler: None,
        };
        let results = reg.search_input(&text_context("demo"));
        let typed = results.iter().find(|r| r.title == "Typed").unwrap();
        let expanded = results.iter().find(|r| r.title == "Expanded").unwrap();
        assert_eq!(
            typed.group_kind,
            flick_domain::ResultGroupKind::InputType,
            "Typed 应走类型匹配入口"
        );
        assert_eq!(
            expanded.group_kind,
            flick_domain::ResultGroupKind::Keyword,
            "Expanded 应走插件展开入口"
        );
        let typed_pos = results.iter().position(|r| r.title == "Typed").unwrap();
        let expanded_pos = results.iter().position(|r| r.title == "Expanded").unwrap();
        assert!(
            typed_pos < expanded_pos,
            "类型匹配应排在插件展开之前，实际 typed={typed_pos} expanded={expanded_pos}"
        );
    }

    /// 构造一个带依赖声明的最小插件 manifest。
    fn plugin_manifest(
        id: &str,
        dependencies: Vec<(&str, flick_domain::DependencyRequirement)>,
    ) -> PluginManifest {
        PluginManifest {
            id: id.into(),
            name: id.into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: flick_domain::PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: dependencies
                .into_iter()
                .map(|(plugin_id, requirement)| flick_domain::PluginDependency {
                    plugin_id: plugin_id.into(),
                    requirement,
                })
                .collect(),
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],

            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    /// 测试用插件替身：manifest + 动作集。
    struct TestPlugin {
        manifest: PluginManifest,
        actions: Vec<ActionSpec>,
        providers: Vec<Arc<dyn flick_domain::SearchProvider>>,
    }

    impl Plugin for TestPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }
        fn actions(&self) -> Vec<ActionSpec> {
            self.actions
                .iter()
                .map(|spec| ActionSpec {
                    remote: false,
                    descriptor: spec.descriptor.clone(),
                    handler: spec.handler.clone(),
                })
                .collect()
        }
    }

    impl flick_domain::SearchProviderPlugin for TestPlugin {
        fn search_providers(&self) -> Vec<Arc<dyn flick_domain::SearchProvider>> {
            self.providers.clone()
        }
    }

    /// 固定返回空结果、可配置 enabled_by_default 的测试 Provider。
    struct StubProvider {
        descriptor: flick_domain::SearchProviderDescriptor,
    }

    #[async_trait::async_trait]
    impl flick_domain::SearchProvider for StubProvider {
        fn descriptor(&self) -> &flick_domain::SearchProviderDescriptor {
            &self.descriptor
        }
        async fn search(
            &self,
            _context: &flick_domain::InputContext,
            _settings: &flick_domain::ConfigSnapshot,
        ) -> Vec<flick_domain::SearchResult> {
            Vec::new()
        }
    }

    #[test]
    fn provider_registration_declares_enabled_setting() {
        let mut reg = ActionRegistry::new();
        let plugin = TestPlugin {
            manifest: plugin_manifest("demo.withprovider", Vec::new()),
            actions: vec![ActionSpec {
                remote: false,
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("demo.withprovider.v1.run"),
                    "Run",
                    vec!["run".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }],
            providers: vec![Arc::new(StubProvider {
                descriptor: flick_domain::SearchProviderDescriptor {
                    id: "px".to_string(),
                    title: "PX".to_string(),
                    enabled_by_default: false,
                    debounce_ms: 0,
                    max_results: 5,
                    result_view: flick_domain::SearchResultView::Grid,
                },
            })],
        };
        reg.register_plugin_with_providers(
            &plugin,
            flick_domain::PluginKind::BuiltInRust,
            flick_domain::SearchProviderPlugin::search_providers(&plugin),
        )
        .unwrap();

        let manifest = reg.manifest("demo.withprovider").expect("manifest");
        let decl = manifest
            .settings
            .iter()
            .find(|d| d.key == "provider_enabled_px")
            .expect("provider_enabled_px setting declared");
        assert_eq!(decl.kind, SettingKind::Bool);
        assert_eq!(decl.default, Some(SettingValue::Bool(false)));
    }

    #[test]
    fn provider_enabled_key_sanitizes_dots() {
        assert_eq!(
            provider_enabled_key("flick.builtin.apps.provider"),
            "provider_enabled_flick_builtin_apps_provider"
        );
        assert_eq!(provider_enabled_key("px"), "provider_enabled_px");
    }

    #[test]
    fn search_input_orders_equal_scores_by_action_id() {
        let mut reg = ActionRegistry::new();
        for id in ["demo.plugin.v1.b", "demo.plugin.v1.a"] {
            let descriptor = ActionDescriptor::new(
                ActionId::from_static(id),
                "Same",
                vec!["same".into()],
                ConcurrencyPolicy::Parallel,
            );
            reg.register_action("flick.test".into(), descriptor, Arc::new(NoopHandler));
        }
        let results = reg.search_input(&text_context("same"));
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].action_id.as_str(), "demo.plugin.v1.a");
        assert_eq!(results[1].action_id.as_str(), "demo.plugin.v1.b");
    }

    #[test]
    fn resolve_dependencies_removes_actions_of_unavailable_plugin() {
        let mut reg = ActionRegistry::new();
        let dependent = TestPlugin {
            manifest: plugin_manifest(
                "demo.dependent",
                vec![(
                    "demo.missing",
                    flick_domain::DependencyRequirement::Required,
                )],
            ),
            actions: vec![ActionSpec {
                remote: false,
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("demo.dependent.v1.run"),
                    "Run",
                    vec!["run".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }],
            providers: vec![],
        };
        reg.register_plugin(&dependent).unwrap();
        let action_id = ActionId::from_static("demo.dependent.v1.run");
        assert!(reg.find_by_id(&action_id).is_some());

        let errors = reg.resolve_dependencies();

        assert_eq!(errors.len(), 1);
        assert!(
            reg.find_by_id(&action_id).is_none(),
            "unavailable plugin actions must be removed"
        );
        // manifest 保留：诊断需要区分「未安装」与「依赖不满足」。
        assert!(reg.plugin_ids().contains(&"demo.dependent".to_string()));
        assert!(!reg.dependency_status("demo.dependent")[0].available);
    }

    #[test]
    fn resolve_dependencies_is_idempotent() {
        let mut reg = ActionRegistry::new();
        let dependent = TestPlugin {
            manifest: plugin_manifest(
                "demo.dependent",
                vec![(
                    "demo.missing",
                    flick_domain::DependencyRequirement::Required,
                )],
            ),
            actions: vec![ActionSpec {
                remote: false,
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("demo.dependent.v1.run"),
                    "Run",
                    vec!["run".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }],
            providers: vec![],
        };
        reg.register_plugin(&dependent).unwrap();
        let first = reg.resolve_dependencies();
        let second = reg.resolve_dependencies();
        assert_eq!(first, second);
        assert_eq!(reg.plugin_ids().len(), 1);
        assert!(
            reg.find_by_id(&ActionId::from_static("demo.dependent.v1.run"))
                .is_none()
        );
    }
}
