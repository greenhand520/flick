//! Surface 注册表：宿主知道「有哪些 Surface」。
//!
//! 创建视图需要宿主的 `App`，所以工厂在这里只是一个不透明句柄：
//! 纯逻辑层只负责「按 `(plugin_id, surface_id)` 存取」，真正能创建视图的工厂由
//! `flick-plugin-ui-gpui` 的同名类型提供。
//!
//! 创建视图的**输入**（[`NativeSurfaceInit`]）倒不含 gpui：它是宿主交给插件的
//! 一份只读描述（谁、哪一页、什么参数、什么主题、从哪来），因此放在本层——
//! 进程外插件拿到的也是同一份数据，只是经 IPC 送过去。

use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use flick_domain::theme::ThemeSnapshot;
use flick_domain::{NativeSurfaceMeta, SurfaceDescriptor};
use flick_plugin_protocol::{SurfaceHost, SurfaceStyle};

/// 创建 Surface 时的只读上下文。
pub struct NativeSurfaceInit<'a> {
    /// 所属插件 id。
    pub plugin_id: &'a str,
    /// Surface 声明的 id（如 `demo.surface`）。
    pub surface_id: &'a str,
    /// 打开 Surface 时携带的参数（与 `SurfaceSession.params` 一致）。
    pub params: &'a BTreeMap<String, String>,
    /// 宿主当前主题快照；新插件应优先使用它。
    pub theme_snapshot: &'a ThemeSnapshot,
    /// 宿主主题（只读快照）。
    pub style: &'a SurfaceStyle,
    /// 回到宿主的出口。
    ///
    /// 有意用 `Rc` 而非 `Arc`：进程内 Surface 只活在 UI 线程上，宿主侧的实现
    /// 也全是不跨线程的闭包；强行 `Arc` 只会逼出一堆 `unsafe impl Send`。
    pub host: Rc<dyn SurfaceHost>,
    /// 插件私有数据存储（daemon 注入；独立 demo 为 None）。
    pub data: Option<Arc<dyn PluginDataStore>>,
    /// 来源 Surface 所属插件 id；顶层打开时为 `None`。
    pub from_plugin_id: Option<&'a str>,
    /// 来源 Surface id；顶层打开时为 `None`。
    pub from_surface_id: Option<&'a str>,
}

impl std::fmt::Debug for NativeSurfaceInit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSurfaceInit")
            .field("plugin_id", &self.plugin_id)
            .field("surface_id", &self.surface_id)
            .field("params", &self.params)
            .field("from_plugin_id", &self.from_plugin_id)
            .field("from_surface_id", &self.from_surface_id)
            .field("has_data", &self.data.is_some())
            .finish_non_exhaustive()
    }
}

/// 视图工厂的不透明句柄。
///
/// 本层不定义 `create`（它需要 gpui 的 `App`）；实现者将 `Self` 向上转型为
/// `dyn Any`，由 gpui 侧向下转型回它自己的工厂 trait。
pub trait SurfaceViewFactory: Any + Send + Sync {
    /// 供 gpui 侧识别工厂的具体类型。
    fn as_any(&self) -> &dyn Any;
}

impl<T: Any + Send + Sync> SurfaceViewFactory for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 把工厂句柄还原成 gpui 侧工厂类型；类型对不上时 `None`。
pub fn downcast_factory<T: Any + Send + Sync>(
    factory: &Arc<dyn SurfaceViewFactory>,
) -> Option<&Arc<T>> {
    factory.as_any().downcast_ref::<Arc<T>>()
}

/// 一条注册项。
pub struct NativeSurfaceMetaEntry {
    /// 宿主侧元数据。
    pub meta: NativeSurfaceMeta,
    /// 创建插件视图的工厂。
    pub factory: Arc<dyn SurfaceViewFactory>,
}

/// `(plugin_id, surface_id)` 到注册项的注册表。
#[derive(Default)]
pub struct NativeSurfaceRegistry {
    /// 注册项；同键后者覆盖前者。
    entries: HashMap<(String, String), NativeSurfaceMetaEntry>,
}

impl NativeSurfaceRegistry {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个工厂及其元数据。
    pub fn register(
        &mut self,
        plugin_id: &str,
        surface_id: &str,
        meta: NativeSurfaceMeta,
        factory: Arc<dyn SurfaceViewFactory>,
    ) {
        self.entries.insert(
            (plugin_id.to_string(), surface_id.to_string()),
            NativeSurfaceMetaEntry { meta, factory },
        );
    }

    /// 按插件 id 与 Surface id 查找工厂。
    pub fn lookup(&self, plugin_id: &str, surface_id: &str) -> Option<Arc<dyn SurfaceViewFactory>> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
            .map(|entry| Arc::clone(&entry.factory))
    }

    /// 按插件 id 与 Surface id 借用工厂句柄。
    ///
    /// 与 [`Self::lookup`] 的区别只在返回值的形状：这里返回的是注册表内部那个
    /// `Arc` 的引用，`as_any()` 因此指向被包住的工厂而非外层 `Arc`，gpui 侧
    /// 靠它把句柄还原成具体类型。
    pub fn factory_ref(&self, plugin_id: &str, surface_id: &str) -> Option<&Arc<dyn SurfaceViewFactory>> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
            .map(|entry| &entry.factory)
    }

    /// 按插件 id 与 Surface id 查找完整注册项。
    pub fn lookup_entry(&self, plugin_id: &str, surface_id: &str) -> Option<&NativeSurfaceMetaEntry> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
    }

    /// 遍历全部注册项：`(插件 id, Surface id, 元数据)`。
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str, &NativeSurfaceMeta)> {
        self.entries
            .iter()
            .map(|((plugin_id, surface_id), entry)| (plugin_id.as_str(), surface_id.as_str(), &entry.meta))
    }

    /// 导出目录所需的 Surface 描述；第一元是归属插件 id。
    pub fn descriptors(&self) -> Vec<(String, SurfaceDescriptor)> {
        self.entries
            .iter()
            .map(|((plugin_id, surface_id), entry)| {
                (
                    plugin_id.clone(),
                    SurfaceDescriptor {
                        id: surface_id.clone(),
                        plugin_id: plugin_id.clone(),
                        title: entry.meta.title.clone(),
                        kind: entry.meta.kind,
                        placement: entry.meta.placement,
                        searches: entry.meta.needs_search,
                        settings_surface: entry.meta.settings_surface,
                    },
                )
            })
            .collect()
    }

    /// 导出宿主侧完整元数据：`(插件 id, Surface id, 元数据)`。
    ///
    /// 与 [`Self::descriptors`] 的区别是不做字段裁剪：`geometry`、
    /// `search_placeholder` 这类只有宿主关心的字段也一并带出，
    /// 供 daemon 同步给运行时（目录展示仍用 `descriptors`）。
    pub fn metas(&self) -> Vec<(String, String, NativeSurfaceMeta)> {
        self.entries
            .iter()
            .map(|((plugin_id, surface_id), entry)| {
                (plugin_id.clone(), surface_id.clone(), entry.meta.clone())
            })
            .collect()
    }

    /// 是否没有任何注册项。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 注册项数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{SurfaceKind, SurfacePlacement};

    struct DummyFactory;

    fn meta(title: &str, needs_search: bool) -> NativeSurfaceMeta {
        NativeSurfaceMeta {
            title: title.into(),
            kind: SurfaceKind::Panel,
            placement: SurfacePlacement::BelowSearchBox,
            needs_search,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: false,
        }
    }

    #[test]
    fn register_then_lookup_returns_factory() {
        let mut registry = NativeSurfaceRegistry::new();
        assert!(registry.is_empty());
        registry.register("demo.plugin", "demo.surface", meta("插件页", false), Arc::new(DummyFactory));
        assert!(!registry.is_empty());
        assert!(registry.lookup("demo.plugin", "demo.surface").is_some());
        assert!(registry.lookup("demo.plugin", "other").is_none());
        assert!(registry.lookup("other", "demo.surface").is_none());
    }

    #[test]
    fn same_key_registration_overwrites() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("p", "s", meta("First", false), Arc::new(DummyFactory));
        registry.register("p", "s", meta("Second", false), Arc::new(DummyFactory));
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry
                .lookup_entry("p", "s")
                .expect("entry should exist")
                .meta
                .title,
            "Second"
        );
    }

    #[test]
    fn descriptors_carry_the_owner_plugin_id() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("demo.plugin", "demo.panel", meta("Demo Panel", true), Arc::new(DummyFactory));

        let descriptors = registry.descriptors();
        assert_eq!(descriptors.len(), 1);
        let (plugin_id, descriptor) = &descriptors[0];
        assert_eq!(plugin_id, "demo.plugin");
        assert_eq!(descriptor.id, "demo.panel");
        assert_eq!(descriptor.title, "Demo Panel");
        assert!(descriptor.searches);
    }

    #[test]
    fn metas_expose_search_requirement() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("p", "with_search", meta("要搜索框", true), Arc::new(DummyFactory));
        registry.register("p", "plain", meta("不要搜索框", false), Arc::new(DummyFactory));
        let metas = registry.metas();
        assert!(metas.iter().any(|(_, _, m)| m.title == "要搜索框" && m.needs_search));
        assert!(metas.iter().any(|(_, _, m)| m.title == "不要搜索框" && !m.needs_search));
    }

    #[test]
    fn iter_walks_every_entry_with_its_key() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("p", "a", meta("A", false), Arc::new(DummyFactory));
        let rows = registry.iter().collect::<Vec<_>>();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].0, rows[0].1, rows[0].2.title.as_str()), ("p", "a", "A"));
    }
}
