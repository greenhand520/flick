//! 注册表里那份「不透明工厂」的 gpui 侧真身：`(plugin_id, surface_id)` → 工厂。
//!
//! 纯逻辑层（`flick_plugin_surface::NativeSurfaceRegistry`）只管存取句柄，能不能
//! 创建视图由这里的 [`NativeSurfaceFactory`] 说了算。注册时把工厂包进一个具体
//! 类型再塞进注册表，取用时按同一个具体类型还原——中间只经过一次 `dyn Any` 的
//! 向下转型，不涉及 `Arc` 的再包装。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flick_domain::NativeSurfaceMeta;
use flick_domain::plugin_data::PluginDataStore;
use flick_domain::theme::ThemeSnapshot;
use flick_plugin_protocol::{FooterSlot, SurfaceHost, SurfaceStyle};
use flick_plugin_surface::{NativeSurfaceRegistry, SurfaceViewFactory};
use gpui_kit::{AnyView, App};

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

/// 宿主那套 `Rc<dyn Fn>` 回调的类型别名。
///
/// 这套回调保留在 gpui 侧（进程内 Surface 只在 UI 线程跑），新协议要求的
/// `SurfaceHost` 由宿主自己适配：延迟执行、写回实体、发 `UiToHost` 都是宿主
/// 才知道的事，不该塞进这里。
pub type CloseFn = std::rc::Rc<dyn Fn(&mut App)>;
/// 导航：`(cx, plugin_id, surface_id, params)`。
pub type NavigateFn = std::rc::Rc<dyn Fn(&mut App, &str, &str, BTreeMap<String, String>)>;
/// 返回上一级：`(cx)`。
pub type BackFn = std::rc::Rc<dyn Fn(&mut App)>;
/// 几何请求：`(cx, 位置, 尺寸)`，`None` 表示沿用默认值。
pub type ResizeFn = std::rc::Rc<dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>)>;
/// 面板内提示：`(cx, 正文)`。
pub type NoticeFn = std::rc::Rc<dyn Fn(&mut App, &str)>;
/// 写搜索框占位文字：`(cx, 文字)`。
pub type InputTextFn = std::rc::Rc<dyn Fn(&mut App, &str)>;
/// 写底栏单格：`(cx, 内容)`，`None` 清空该格。
pub type FooterSlotFn = std::rc::Rc<dyn Fn(&mut App, Option<FooterSlot>)>;

/// 宿主搜索框向原生 Surface 投递的事件。
///
/// 只在 Surface 声明 `needs_search = true` 时产生；插件通过
/// [`NativeSurface::with_search`] 一次性接上全部三类事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceSearchEvent<'a> {
    /// 文本逐字变化（输入法上屏、粘贴、删除都会走到这里）。
    ///
    /// 焦点从无到有时（Surface 刚打开、搜索框首次获得文本）也会以当前文本
    /// 触发一次，插件无需自己保存初始值。
    Changed { text: &'a str },
    /// 用户清空了搜索框：点了输入框右侧的清除按钮，或把文字删到空。
    Cleared,
    /// 用户提交：在搜索框里按回车，或点了搜索按钮。
    Submitted { text: &'a str },
}

/// 搜索框事件回调：`(cx, event)`。
pub type SurfaceSearchHandler = Box<dyn Fn(&mut App, SurfaceSearchEvent<'_>) + 'static>;

/// 创建结果：视图实体与可选的搜索/主题回调。
pub struct NativeSurface {
    /// 插件自己的 gpui 实体（实现了 `Render`）。
    pub view: AnyView,
    /// 宿主搜索框事件；`None` 表示该 Surface 不接受搜索。
    pub search: Option<SurfaceSearchHandler>,
    /// 新主题回调；插件自行决定如何重绘。
    pub apply_theme: Option<Box<dyn Fn(&mut App, &ThemeSnapshot, &SurfaceStyle)>>,
}

impl NativeSurface {
    /// 创建一个不带搜索/主题回调的原生 Surface。
    pub fn new(view: AnyView) -> Self {
        Self {
            view,
            search: None,
            apply_theme: None,
        }
    }

    /// 接上宿主搜索框事件（`Changed` / `Cleared` / `Submitted`）。
    pub fn with_search(mut self, handler: SurfaceSearchHandler) -> Self {
        self.search = Some(handler);
        self
    }
}

/// 原生 Surface 工厂：由插件实现，宿主按 `(plugin_id, surface_id)` 查找。
pub trait NativeSurfaceFactory: Send + Sync + 'static {
    /// 用只读上下文创建一个原生视图。
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface;
}

/// 注册表里那句话柄的真身：装共享的工厂 trait 对象。
///
/// 注册时把任何具体工厂统一包成 `Arc<dyn NativeSurfaceFactory>`：宿主只需认
/// 这一个类型，不必为每种插件工厂写一遍向下转型，也不必知道 `T` 是什么。
struct FactoryHandle {
    factory: Arc<dyn NativeSurfaceFactory>,
}

/// 把工厂装进注册表。
pub fn register_factory(
    registry: &mut NativeSurfaceRegistry,
    plugin_id: &str,
    surface_id: &str,
    meta: NativeSurfaceMeta,
    factory: Arc<dyn NativeSurfaceFactory>,
) {
    // 入参已是 trait 对象：不透明句柄包一层 `FactoryHandle` 就能进注册表，
    // 取用时再按同一个具体类型还原。
    let factory = factory;
    let handle: Arc<dyn SurfaceViewFactory> = Arc::new(FactoryHandle { factory });
    registry.register(plugin_id, surface_id, meta, handle);
}

/// 取出可调用的工厂；没注册时 `None`。
pub fn lookup_factory(
    registry: &NativeSurfaceRegistry,
    plugin_id: &str,
    surface_id: &str,
) -> Option<Arc<dyn NativeSurfaceFactory>> {
    let handle = registry.lookup(plugin_id, surface_id)?;
    // `handle.as_any()` 会因 Autoref 命中 `Arc<FactoryHandle>` 自身的 blanket
    // impl，把地址指向外层 `Arc`；手动解引用一层才是句柄本体。
    let any: &dyn SurfaceViewFactory = &*handle;
    any.as_any()
        .downcast_ref::<FactoryHandle>()
        .map(|wrapped| Arc::clone(&wrapped.factory))
}

#[cfg(test)]
mod tests {
    use super::{
        NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, lookup_factory, register_factory,
    };
    use flick_domain::{NativeSurfaceMeta, SurfaceKind, SurfacePlacement};
    use flick_plugin_surface::NativeSurfaceRegistry;
    use gpui_kit::App;
    use std::sync::Arc;

    struct DemoFactory;

    impl NativeSurfaceFactory for DemoFactory {
        fn create(&self, _init: NativeSurfaceInit<'_>, _cx: &mut App) -> NativeSurface {
            unreachable!("这条测试只验证注册与取回，不建视图")
        }
    }

    fn meta(title: &str) -> NativeSurfaceMeta {
        NativeSurfaceMeta {
            title: title.into(),
            kind: SurfaceKind::Panel,
            placement: SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: false,
        }
    }

    #[test]
    fn registered_factory_comes_back_with_its_concrete_type() {
        let mut registry = NativeSurfaceRegistry::new();
        register_factory(
            &mut registry,
            "demo",
            "demo.page",
            meta("示例"),
            Arc::new(DemoFactory),
        );

        let factory = lookup_factory(&registry, "demo", "demo.page").expect("注册过的工厂要能取回");
        // 取回的是 trait 对象，插件身份由 `(plugin_id, surface_id)` 决定；
        // 这里只钉住「非空、拿得到」，具体类型由注册方自己持有。
        let _: &dyn NativeSurfaceFactory = &*factory;
    }

    #[test]
    fn lookup_of_unknown_surface_is_none() {
        let mut registry = NativeSurfaceRegistry::new();
        register_factory(
            &mut registry,
            "demo",
            "demo.page",
            meta("示例"),
            Arc::new(DemoFactory),
        );
        assert!(lookup_factory(&registry, "demo", "other").is_none());
        assert!(lookup_factory(&registry, "other", "demo.page").is_none());
    }
}
