//! 原生 Surface 契约：插件用 gpui 自绘，宿主按 `(plugin_id, surface_id)` 查找。
//!
//! 仅在 `feature = "gpui"` 时编译；daemon / headless 不依赖本模块。

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{AnyView, App, Rgba};

/// 把 `(r,g,b,a)` 四元组转换为 gpui `Rgba`（供外壳与原生视图共用）。
pub fn col(color: impl Into<(u8, u8, u8, u8)>) -> Rgba {
    let (r, g, b, a) = color.into();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}

use crate::footer::FooterSlot;
use crate::style::SurfaceStyle;
use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{NativeSurfaceMeta, SurfaceDescriptor};

/// 创建原生 Surface 时的只读上下文。
pub struct NativeSurfaceInit<'a> {
    /// 所属插件 id。
    pub plugin_id: &'a str,
    /// Surface 声明的 id（如 `demo.surface`）。
    pub surface_id: &'a str,
    /// 打开 Surface 时携带的参数（与 `SurfaceSession.params` 一致）。
    pub params: &'a BTreeMap<String, String>,
    /// 宿主当前主题快照；新插件应优先使用它。
    pub theme_snapshot: &'a flick_domain::theme::ThemeSnapshot,
    /// 宿主主题（只读快照）。
    pub style: &'a SurfaceStyle,
    /// 回到宿主的出口。
    pub host: NativeSurfaceHost,
    /// 插件私有数据存储（daemon 注入；独立 demo 为 None）。
    pub data: Option<Arc<dyn PluginDataStore>>,
    /// 来源 Surface 所属插件 id；顶层打开时为 `None`。
    pub from_plugin_id: Option<&'a str>,
    /// 来源 Surface id；顶层打开时为 `None`。
    pub from_surface_id: Option<&'a str>,
}

/// 底栏单格写入回调：`(cx, 内容)`，`None` 表示清空该格。
pub type FooterSlotFn = Rc<dyn Fn(&mut App, Option<FooterSlot>)>;

/// 原生 Surface 访问宿主的最小出口。
#[derive(Clone)]
pub struct NativeSurfaceHost {
    /// 请求宿主关闭当前 Surface（走现有 Surface 关闭流程）。
    pub close: Rc<dyn Fn(&mut App)>,
    /// 导航到另一个 Surface：`(cx, plugin_id, surface_id, params)`。
    ///
    /// `plugin_id` 为目标 Surface 所属插件 id（必填），宿主按
    /// `(plugin_id, surface_id)` 精确解析。
    pub navigate: Rc<dyn Fn(&mut App, &str, &str, BTreeMap<String, String>)>,
    /// 返回上一级。
    pub back: Rc<dyn Fn(&mut App)>,
    /// 按自身内容请求窗口位置与尺寸：`(cx, 位置, 尺寸)`，单位逻辑像素。
    ///
    /// 两个参数都是 `Option`，`None` 表示「这一项沿用默认值」：
    /// - 位置 `Some((x, y))`：相对面板窗口左上角的坐标。
    /// - 尺寸 `Some((宽, 高))`：窗口（独立窗形态）或面板卡片（内嵌形态）的大小。
    ///
    /// 内嵌形态两者都生效；独立窗口形态只能改窗口大小——Wayland 下客户端无法
    /// 设定 toplevel 绝对坐标，位置请求会被忽略（合成器决定窗口落在哪块屏）。
    /// 宿主按下限 [`flick_domain::SURFACE_MIN_SIDE`] 与当前屏幕夹取，因此插件
    /// 给出多大的值都不会产生不可用或超出屏幕的窗口。
    ///
    /// 只在**内容几何变化时**调用（例如布局完成后比较新旧值），宿主也会做
    /// 「值没变就早退」的保护；不要在 `render` 里无条件调用，重复请求会引发
    /// 无意义的窗口重排。
    ///  host.resize 的调用时机有两种：插件可以在 create 里立即调（探针就是这么做的），
    /// 也可以在自身 render 里调。这两种时机宿主都处在「借用中」：
    //
    //  - 独立窗：DetachedSurfaceView::new / render 都跑在窗口的 update 栈里。
    // cx.update_window(handle, …) 最终走 App::update_window_erased（gpui-pre-0.3.14/src/app.rs:3361-3382）：
    //    cx.windows.get_mut(window_id).and_then(Option::take) —— 窗口已被取出在栈上，这里拿到 None，
    // 闭包根本不执行，最后 result.context("window not found")（:2460-2474）返回 Err。
    // let _ = 把它吞掉 → 插件请求了尺寸，窗口纹丝不动，且无任何报错。
    //  - 内嵌面板：weak.update(cx, …) 走 EntityMap::update，实体正被租用时会
    // double_lease_panic("update", …)（gpui-pre-0.3.14/src/app/entity_map.rs:192、:311-312，
    // 消息 cannot update {type} while it is already being updated）。那是 panic，不是静默失败。
    pub resize: Rc<dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>)>,
    /// 发一条桌面通知：`(cx, 正文)`。
    ///
    /// 宿主转交桌面通知服务（`org.freedesktop.Notifications`），不走面板内
    /// 提示条。通知中心不可用时只记日志，调用方无需处理失败。可在任何时机
    /// 调用（创建期、事件回调、`render` 中由用户交互触发），宿主内部会推迟到
    /// 本轮 effect 再投递，避免在借用窗口/实体时重入。
    pub notice: Rc<dyn Fn(&mut App, &str)>,
    /// 运行期修改宿主搜索框的占位文字：`(cx, 占位文字)`。
    ///
    /// Surface 声明里的 `search_placeholder` 只在注册时确定；插件若要在运行
    /// 期跟随内容变化（例如切换了内部标签页），用这个回调。可在任何时机调用
    /// （创建期、事件回调、`render` 中由用户交互触发），宿主内部会推迟到本轮
    /// effect 再写入输入控件，避免在借用窗口/实体时重入。
    pub set_search_placeholder: Rc<dyn Fn(&mut App, &str)>,
    /// 改写宿主搜索框的文本：`(cx, 新文本)`。
    ///
    /// 用于插件把自身状态回填到搜索框（例如切换了文件类型，仍想保留原关键词）。
    /// 与 `set_search_placeholder` 同理推迟到本轮 effect 再写入，且这次写入
    /// **不会**再回调插件（否则插件与搜索框会互相触发）。`needs_search=false`
    /// 的 Surface 没有搜索框，调用被忽略。
    pub set_search_text: Rc<dyn Fn(&mut App, &str)>,
    /// 写底栏左格（状态 / 结果）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 只有声明了 `NativeSurfaceMeta::footer = true` 的 Surface 才生效，
    /// 否则宿主丢弃这次写入。可在任何时机调用（包括 `render` 内），宿主内部
    /// 推迟到本轮 effect 再写入，避免在借用实体时改状态。
    pub set_status: FooterSlotFn,
    /// 写底栏中格（信息）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 用 [`FooterSlot::warning`] / [`FooterSlot::error`] 决定染色，
    /// [`FooterSlot::info`] 为默认色。其余同 [`Self::set_status`]。
    pub set_message: FooterSlotFn,
    /// 写底栏右格（快捷键 / 短帮助）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 该格渲染时忽略语气，恒用默认色。其余同 [`Self::set_status`]。
    pub set_hint: FooterSlotFn,
}

impl NativeSurfaceHost {
    /// 全部回调都丢弃的宿主出口：给不关心宿主的测试与占位使用。
    pub fn noop() -> Self {
        Self {
            close: Rc::new(|_| {}),
            navigate: Rc::new(|_, _, _, _| {}),
            back: Rc::new(|_| {}),
            resize: Rc::new(|_, _, _| {}),
            notice: Rc::new(|_, _| {}),
            set_search_placeholder: Rc::new(|_, _| {}),
            set_search_text: Rc::new(|_, _| {}),
            set_status: Rc::new(|_, _| {}),
            set_message: Rc::new(|_, _| {}),
            set_hint: Rc::new(|_, _| {}),
        }
    }
}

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
    ///
    /// 紧随一条 `Changed { text: "" }` 之后投递，插件可以只处理 `Cleared`
    /// 而忽略那条空的 `Changed`。
    Cleared,
    /// 用户提交：在搜索框里按回车，或点了搜索按钮。
    ///
    /// 宿主**不会**再把这次回车当成自己的提交（不会去执行动作搜索），
    /// 全部处理权交给插件。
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
    pub apply_theme:
        Option<Box<dyn Fn(&mut App, &flick_domain::theme::ThemeSnapshot, &SurfaceStyle)>>,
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
    ///
    /// 只有声明了 `needs_search = true` 的 Surface 会收到事件；没有声明时
    /// 宿主不会调这个回调，插件不必自己判断。
    pub fn with_search(mut self, handler: SurfaceSearchHandler) -> Self {
        self.search = Some(handler);
        self
    }
}

/// 原生 Surface 工厂：由插件实现，宿主按 `(plugin_id, surface_id)` 查找。
pub trait NativeSurfaceFactory: Send + Sync {
    /// 用只读上下文创建一个原生视图。
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface;
}

/// 原生 Surface 注册项：宿主侧元数据 + 插件视图工厂。
pub struct NativeSurfaceEntry {
    /// 宿主侧元数据。
    pub meta: NativeSurfaceMeta,
    /// 创建插件视图的工厂。
    pub factory: Arc<dyn NativeSurfaceFactory>,
}

/// `(plugin_id, surface_id)` 到原生注册项的注册表。
#[derive(Default)]
pub struct NativeSurfaceRegistry {
    /// 注册项；同键后者覆盖前者。
    entries: HashMap<(String, String), NativeSurfaceEntry>,
}

impl NativeSurfaceRegistry {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个原生工厂及其元数据。
    pub fn register(
        &mut self,
        plugin_id: &str,
        surface_id: &str,
        meta: NativeSurfaceMeta,
        factory: Arc<dyn NativeSurfaceFactory>,
    ) {
        self.entries.insert(
            (plugin_id.to_string(), surface_id.to_string()),
            NativeSurfaceEntry { meta, factory },
        );
    }

    /// 按插件 id 与 Surface id 查找工厂。
    pub fn lookup(
        &self,
        plugin_id: &str,
        surface_id: &str,
    ) -> Option<Arc<dyn NativeSurfaceFactory>> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
            .map(|entry| Arc::clone(&entry.factory))
    }

    /// 按插件 id 与 Surface id 查找完整注册项。
    pub fn lookup_entry(&self, plugin_id: &str, surface_id: &str) -> Option<&NativeSurfaceEntry> {
        self.entries
            .get(&(plugin_id.to_string(), surface_id.to_string()))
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

    struct PanicFactory;

    impl NativeSurfaceFactory for PanicFactory {
        fn create(&self, _init: NativeSurfaceInit<'_>, _cx: &mut App) -> NativeSurface {
            panic!("tests never create views")
        }
    }

    fn meta(title: &str, needs_search: bool) -> NativeSurfaceMeta {
        NativeSurfaceMeta {
            title: title.into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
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
        registry.register(
            "demo.plugin",
            "demo.surface",
            meta("插件页", false),
            Arc::new(PanicFactory),
        );
        assert!(!registry.is_empty());
        assert!(registry.lookup("demo.plugin", "demo.surface").is_some());
        assert!(registry.lookup("demo.plugin", "other").is_none());
        assert!(registry.lookup("other", "demo.surface").is_none());
    }

    #[test]
    fn same_key_registration_overwrites() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register("p", "s", meta("First", false), Arc::new(PanicFactory));
        registry.register("p", "s", meta("Second", false), Arc::new(PanicFactory));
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
    fn registry_descriptors_come_from_native_metadata() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register(
            "demo.plugin",
            "demo.panel",
            NativeSurfaceMeta {
                title: "Demo Panel".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                needs_search: true,
                search_placeholder: Some("输入关键词".into()),
                geometry: None,
                footer: false,
                settings_surface: false,
            },
            Arc::new(PanicFactory),
        );

        let descriptors = registry.descriptors();
        assert_eq!(descriptors.len(), 1);
        let (plugin_id, descriptor) = &descriptors[0];
        assert_eq!(plugin_id, "demo.plugin");
        assert_eq!(descriptor.id, "demo.panel");
        assert_eq!(descriptor.title, "Demo Panel");
        assert!(descriptor.searches);
    }

    /// 事件只描述宿主侧发生的事，不携带宿主状态：`Cleared` 没有文本，
    /// `Changed`/`Submitted` 借用调用方传入的切片（零拷贝）。
    #[test]
    fn search_event_carries_caller_text() {
        let text = String::from("报告");
        let changed = SurfaceSearchEvent::Changed { text: &text };
        assert_eq!(changed, SurfaceSearchEvent::Changed { text: "报告" });
        assert_eq!(
            SurfaceSearchEvent::Submitted { text: &text },
            SurfaceSearchEvent::Submitted { text: "报告" }
        );
        assert_ne!(SurfaceSearchEvent::Cleared, changed);
    }

    #[test]
    fn registry_exposes_search_requirement() {
        let mut registry = NativeSurfaceRegistry::new();
        registry.register(
            "p",
            "with_search",
            meta("要搜索框", true),
            Arc::new(PanicFactory),
        );
        registry.register(
            "p",
            "plain",
            meta("不要搜索框", false),
            Arc::new(PanicFactory),
        );
        let metas = registry.metas();
        assert!(
            metas
                .iter()
                .any(|(_, _, m)| m.title == "要搜索框" && m.needs_search)
        );
        assert!(
            metas
                .iter()
                .any(|(_, _, m)| m.title == "不要搜索框" && !m.needs_search)
        );
    }
}
