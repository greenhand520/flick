//! 原生 Surface 契约：插件用 gpui 自绘，宿主按 `(plugin_id, surface_id)` 查找。
//!
//! 仅在 `feature = "gpui"` 时编译；daemon / headless 不依赖本模块。

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{AnyView, App};

use crate::style::SurfaceStyle;
use flick_domain::catalog::PluginCatalog;

/// 创建原生 Surface 时的只读上下文。
pub struct NativeSurfaceInit<'a> {
    /// 所属插件 id。
    pub plugin_id: &'a str,
    /// Surface 声明的 id（如 `flick.plugin.page`）。
    pub surface_id: &'a str,
    /// 打开 Surface 时携带的参数（与 `SurfaceSession.params` 一致）。
    pub params: &'a BTreeMap<String, String>,
    /// 宿主当前主题，插件首次绘制时使用。
    pub theme: flick_domain::ThemeMode,
    /// 宿主当前主题快照；新插件应优先使用它。
    pub theme_snapshot: &'a flick_domain::theme::ThemeSnapshot,
    /// 宿主主题（只读快照）。
    pub style: &'a SurfaceStyle,
    /// 只读的插件贡献目录（同一插件内的贡献可由 `params` 携带，此字段为可选补充）。
    pub catalog: Option<&'a dyn PluginCatalog>,
    /// 回到宿主的出口。
    pub host: NativeSurfaceHost,
    /// 来源 Surface 所属插件 id；顶层打开时为 `None`。
    pub from_plugin_id: Option<&'a str>,
    /// 来源 Surface id；顶层打开时为 `None`。
    pub from_surface_id: Option<&'a str>,
}

/// 原生 Surface 访问宿主的最小出口。
#[derive(Clone)]
pub struct NativeSurfaceHost {
    /// 请求宿主关闭当前 Surface（走现有 Surface 关闭流程）。
    pub close: Rc<dyn Fn(&mut App)>,
    /// 导航到另一个 Surface：`(cx, plugin_id, surface_id, params)`。
    ///
    /// `plugin_id` 为目标 Surface 所属插件 id（必填），宿主按
    /// `(plugin_id, surface_id)` 精确解析。
    pub navigate: Rc<dyn Fn(&mut App, &str, &str, std::collections::BTreeMap<String, String>)>,
    /// 返回上一级。
    pub back: Rc<dyn Fn(&mut App)>,
}

/// 创建结果：视图实体 + 可选的搜索文本推送入口。
pub struct NativeSurface {
    /// 插件自己的 gpui 实体（实现了 `Render`）。
    pub view: AnyView,
    /// 宿主搜索框文本变化时调用；`None` 表示该 Surface 不接受搜索。
    pub push_search: Option<Box<dyn Fn(&mut App, &str)>>,
    /// 可选的主题切换回调；插件自行决定如何重绘。
    pub apply_theme: Option<Box<dyn Fn(&mut App, flick_domain::ThemeMode, &SurfaceStyle)>>,
    /// 新主题回调；存在时优先于 `apply_theme`。
    pub apply_theme_snapshot:
        Option<Box<dyn Fn(&mut App, &flick_domain::theme::ThemeSnapshot, &SurfaceStyle)>>,
}

impl NativeSurface {
    /// 创建一个不带主题回调的原生 Surface。
    pub fn new(
        view: AnyView,
        push_search: Option<Box<dyn Fn(&mut App, &str)>>,
    ) -> Self {
        Self {
            view,
            push_search,
            apply_theme: None,
            apply_theme_snapshot: None,
        }
    }
}

/// 原生 Surface 工厂：由插件实现，宿主按 `(plugin_id, surface_id)` 查找。
pub trait NativeSurfaceFactory: Send + Sync {
    /// 用只读上下文创建一个原生视图。
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface;
}

/// `(plugin_id, surface_id)` 到工厂的注册表。
#[derive(Default)]
pub struct NativeSurfaceRegistry {
    /// 注册项；同键后者覆盖前者。
    entries: HashMap<(String, String), Arc<dyn NativeSurfaceFactory>>,
}

impl NativeSurfaceRegistry {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个原生工厂。
    pub fn register(
        &mut self,
        plugin_id: &str,
        surface_id: &str,
        factory: Arc<dyn NativeSurfaceFactory>,
    ) {
        self.entries
            .insert((plugin_id.to_string(), surface_id.to_string()), factory);
    }

    /// 按插件 id 与 Surface id 查找工厂。
    pub fn lookup(&self, plugin_id: &str, surface_id: &str) -> Option<Arc<dyn NativeSurfaceFactory>> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
            .cloned()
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

    struct PanicFactory;

    impl NativeSurfaceFactory for PanicFactory {
        fn create(&self, _init: NativeSurfaceInit<'_>, _cx: &mut App) -> NativeSurface {
            panic!("tests never create views")
        }
    }

    #[test]
    fn register_then_lookup_returns_factory() {
        let mut registry = NativeSurfaceRegistry::new();
        assert!(registry.is_empty());
        registry.register(
            "flick.builtin.plugin_page",
            "flick.plugin.page",
            Arc::new(PanicFactory),
        );
        assert!(!registry.is_empty());
        assert!(registry
            .lookup("flick.builtin.plugin_page", "flick.plugin.page")
            .is_some());
        assert!(registry.lookup("flick.builtin.plugin_page", "other").is_none());
        assert!(registry.lookup("other", "flick.plugin.page").is_none());
    }

    #[test]
    fn same_key_registration_overwrites() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("p", "s", Arc::new(PanicFactory));
        registry.register("p", "s", Arc::new(PanicFactory));
        assert_eq!(registry.len(), 1);
    }
}
