//! ActionRegistry — 存储与其处理器配对的 ActionDescriptors。

use flick_search::PluginIndex;
use flick_search::ProviderRegistry;
use flick_search::rank::{RankCandidate, rank_candidates};
use flick_domain::{
    ActionDescriptor, ActionId, DependencyStatus, InputContext, InputType,
    PluginKind, PluginManifest, PluginProfile, RouteItem, SearchProvider,
};
use flick_plugin::{
    ActionHandler, Plugin, PluginLifecycle, PluginRegistrationError, SurfaceHandler,
    validate_manifest,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// 单次搜索最多返回多少条 action candidates（设计文档 §9 约束 8）。
pub const MAX_ACTION_RESULTS: usize = 100;

/// 注册表中的一个条目：描述符 + 处理器 + 所属插件 id。
struct Entry {
    descriptor: ActionDescriptor,
    handler: Arc<dyn ActionHandler>,
    /// 所有动作都必须归属某个插件。
    plugin_id: String,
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
    /// 插件 id → Surface 交互处理器。
    surface_handlers: HashMap<(String, String), Arc<dyn SurfaceHandler>>,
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
            surface_handlers: HashMap::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
        }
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
        kind: Option<PluginKind>,
    ) -> Result<(), PluginRegistrationError> {
        let mut manifest = plugin.manifest();
        // 外部插件由宿主强制标记为 `ExtRust`；内置插件传 `None` 保留 manifest 原值。
        if let Some(kind) = kind {
            manifest.kind = kind;
        }
        let lifecycle = plugin.lifecycle();
        let actions = plugin.actions();

        // 1. 纯静态校验（不依赖其它插件信息）。
        validate_manifest(&manifest, &actions)?;
        // 2. 唯一需要注册表状态的规则：ActionId 冲突。
        for spec in &actions {
            if self.entries.contains_key(&spec.descriptor.id) {
                return Err(PluginRegistrationError::IdCollision {
                    action_id: spec.descriptor.id.as_str().to_string(),
                });
            }
        }
        // 2b. Surface id 全局唯一：`open_surface` 只按 surface_id 定位插件，
        //     两个插件声明同名 Surface 会让导航随机落到其中一个。与 ActionId 冲突
        //     一样需要注册表状态（同插件内重复已由 `validate_manifest` 挡住）。
        for surface in &manifest.surfaces {
            let duplicated = self
                .plugins
                .iter()
                .any(|(_, existing)| existing.surfaces.iter().any(|s| s.id == surface.id));
            if duplicated {
                return Err(PluginRegistrationError::SurfaceIdCollision {
                    surface_id: surface.id.clone(),
                });
            }
        }
        // 3. Provider 预检：id 全局唯一。任何一个冲突都整体拒绝，避免半注册状态；
        //    同一插件在同一次返回里重复声明也算冲突。
        let providers = plugin.search_providers();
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
                },
            );
        }
        for (surface_id, handler) in plugin.surface_handlers() {
            // 只登记 manifest 已声明的 Surface，避免隐式多出不可见入口。
            if manifest.surfaces.iter().any(|surface| surface.id == surface_id) {
                self.surface_handlers
                    .insert((manifest.id.clone(), surface_id), handler);
            }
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

    /// 注册内置插件：沿用 manifest 自带的 `kind`。
    pub fn register_plugin(&mut self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_kind(plugin, None)
    }

    /// 解析所有已注册插件的依赖关系，并把结果应用到注册表。
    ///
    /// 必需依赖（含传递）不满足的插件会被标记为不可用：其动作、
    /// Surface 处理器与生命周期句柄一并移除，manifest 保留以便诊断
    /// 区分「未安装」与「依赖不满足」。
    ///
    /// 返回全部 `DependencyMissing` 错误，不短路。幂等。
    pub fn resolve_dependencies(&mut self) -> Vec<PluginRegistrationError> {
        let resolution = flick_plugin::resolve_dependencies(self.plugins.as_map());
        for plugin_id in &resolution.unavailable {
            self.entries
                .retain(|_, entry| entry.plugin_id != *plugin_id);
            self.surface_handlers
                .retain(|(owner, _), _| owner != plugin_id);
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

    /// 返回全部已注册插件的清单快照（按插件 id 升序）。
    ///
    /// 宿主据此把插件声明的设置项注册进设置系统。
    /// 按查询上下文检索插件本身（插件行候选）。
    pub fn search_plugins(&self, context: &flick_domain::InputContext) -> Vec<flick_search::PluginMatch> {
        self.plugins.search_plugins(context)
    }

    /// 查找声明了某 Surface 的插件及其处理器。
    ///
    /// Surface id 在整个宿主内唯一（注册时已强制），因此至多命中一个插件。
    /// 若该插件声明了 Surface 但处理器已被移除（例如依赖不满足被标记不可用），
    /// 这里返回 `None`，由调用方报「未注册的 Surface」，不要误以为可回退到别的插件。
    pub fn plugin_for_surface(
        &self,
        surface_id: &str,
    ) -> Option<(String, Arc<dyn SurfaceHandler>)> {
        for (plugin_id, manifest) in self.plugins.iter() {
            if !manifest.surfaces.iter().any(|surface| surface.id == surface_id) {
                continue;
            }
            if let Some(handler) = self
                .surface_handlers
                .get(&(plugin_id.clone(), surface_id.to_string()))
                .cloned()
            {
                return Some((plugin_id.clone(), handler));
            }
            // 声明了但没有可用处理器（如被依赖解析移除）：继续扫描，避免提前返回错过后续插件。
        }
        None
    }

    /// 本次查询应参与的 Provider（按 id 升序，保证确定性）。
    pub fn providers_for_query(&self, context: &InputContext) -> Vec<Arc<dyn SearchProvider>> {
        self.providers.for_query(context)
    }

    /// 生成插件目录快照，供插件页动作读取单个插件的贡献。
    pub fn catalog_snapshot(&self) -> std::sync::Arc<crate::catalog::CatalogSnapshot> {
        let actions = self.entries.iter().map(|(_, entry)| {
            (entry.plugin_id.as_str(), &entry.descriptor)
        });
        std::sync::Arc::new(crate::catalog::CatalogSnapshot::build(
            self.plugins.iter().map(|(_, manifest)| manifest),
            actions,
            self.providers.descriptors().into_iter(),
        ))
    }

    pub fn plugin_manifests(&self) -> Vec<PluginManifest> {
        self.plugins.iter().map(|(_, manifest)| manifest.clone()).collect()
    }

    /// 按插件 id 返回 manifest；用于宿主回填展示信息。
    pub fn manifest(&self, plugin_id: &str) -> Option<&PluginManifest> {
        self.plugins.get(plugin_id)
    }

    /// 返回给定动作所属插件的 id；所有动作都有归属。
    pub fn plugin_id_for_action(&self, id: &ActionId) -> Option<&str> {
        self.entries.get(id).map(|entry| entry.plugin_id.as_str())
    }

    /// 返回持有给定动作的插件 manifest。
    pub fn plugin_for_action(&self, id: &ActionId) -> Option<&PluginManifest> {
        self.plugins.get(self.plugin_id_for_action(id)?)
    }

    /// 返回某插件某个 Surface 的交互处理器（若有注册）。
    pub fn surface_handler_for(
        &self,
        plugin_id: &str,
        surface_id: &str,
    ) -> Option<Arc<dyn SurfaceHandler>> {
        self.surface_handlers
            .get(&(plugin_id.to_string(), surface_id.to_string()))
            .cloned()
    }

    /// 返回所有 Public、输入匹配且显式 `search_invocable` 的 [`ActionId`]。
    ///
    /// 这些动作允许在搜索阶段被调用（必须只读、无副作用）：结果为
    /// `ActionOutcome::Data` 时由运行时归一化为执行项。
    pub fn search_invocable_actions(&self, input_kind: InputType) -> Vec<ActionId> {
        self.entries
            .values()
            .filter(|entry| {
                let d = &entry.descriptor;
                d.visibility == flick_domain::ActionVisibility::Public
                    && d.search_invocable
                    && (d.supported_inputs.is_empty() || d.supported_inputs.contains(&input_kind))
            })
            .map(|entry| entry.descriptor.id.clone())
            .collect()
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

        rank_candidates(&candidates, context)
            .into_iter()
            .take(MAX_ACTION_RESULTS)
            .map(|ranked| {
                let mut item = RouteItem::action(
                    ranked.descriptor.id.clone(),
                    ranked.descriptor.title.clone(),
                    ranked.score,
                );
                item.facet = ranked.facet;
                item.matched_field = Some(ranked.matched_field);
                item.matched_range = ranked.matched_range;
                item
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
        surfaces: Vec::new(),
        supported_os: Vec::new(),
        supported_architectures: Vec::new(),
        needs_search: false,
    
        capabilities: vec![],
        capability_dependencies: vec![],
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
        reg.register_action(
            "flick.test".into(),
            ActionDescriptor::new(
                ActionId::from_static("demo.short"),
                "Demo A",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            Arc::new(NoopHandler),
        );
        reg.register_action(
            "flick.test".into(),
            ActionDescriptor::new(
                ActionId::from_static("demo.long"),
                "Demo B",
                vec![],
                ConcurrencyPolicy::Parallel,
            ),
            Arc::new(NoopHandler),
        );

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
        url_only.supported_inputs = vec![InputType::Url];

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
        descriptor.supported_inputs = vec![InputType::File];
        descriptor.file_extensions = vec!["rs".into()];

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
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }
;
        let descriptor = ActionDescriptor::new(
            ActionId::from_static("demo.plugin.v1.run"),
            "Unrelated",
            vec![],
            ConcurrencyPolicy::Parallel,
        );
        let mut entries = HashMap::new();
        entries.insert(
            descriptor.id.clone(),
            Entry {
                descriptor,
                handler: Arc::new(NoopHandler),
                plugin_id: "demo.plugin".into(),
            },
        );
        let mut plugins = PluginIndex::new();
        plugins.insert(manifest);
        let reg = ActionRegistry {
            entries,
            plugins,
            providers: ProviderRegistry::new(),
            surface_handlers: HashMap::new(),
            lifecycles: HashMap::new(),
            dependency_status: HashMap::new(),
            unavailable: HashSet::new(),
            capabilities: HashMap::new(),
            usage: None,
        };

        let results = reg.search_input(&text_context("demo"));
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Unrelated");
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
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
        
            capabilities: vec![],
            capability_dependencies: vec![],
        }

    }

    /// 测试用插件替身：manifest + 动作集。
    struct TestPlugin {
        manifest: PluginManifest,
        actions: Vec<ActionSpec>,
    }

    impl Plugin for TestPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }
        fn actions(&self) -> Vec<ActionSpec> {
            self.actions
                .iter()
                .map(|spec| ActionSpec {
                    descriptor: spec.descriptor.clone(),
                    handler: spec.handler.clone(),
                })
                .collect()
        }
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
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("demo.dependent.v1.run"),
                    "Run",
                    vec!["run".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }],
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
                descriptor: ActionDescriptor::new(
                    ActionId::from_static("demo.dependent.v1.run"),
                    "Run",
                    vec!["run".into()],
                    ConcurrencyPolicy::Parallel,
                ),
                handler: Arc::new(NoopHandler),
            }],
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
