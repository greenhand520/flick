//! 「网页收藏」插件的管理界面（原生自绘 Surface，基于 gpui-kit）。
//!
//! 这个 Surface 是插件登记的 `settings_surface`：设置页里「打开设置界面」
//! 按钮、以及搜索里的「网页收藏」动作（`flick.builtin.web_favorite.open`）
//! 都打开它。界面上直接管理插件自管的全部数据——搜索引擎、分类、网站，以及
//! 各自的图标；保存即写宿主存储（`PluginDataStore`），搜索侧立刻可见。
//!
//! 数据来自 `flick_builtins::web_favorite::shared_slot()`：插件注册时
//! 就是同一份进程级槽位，因此这里读写的正是搜索结果用的数据。
//!
//! 文件组织：
//!
//! - `view.rs`：`ManagerView` 状态与构造、数据读写（`read`/`commit`/`field`）、
//!   通用控件（输入框、分页胶囊、图标选择）、新增表单的草稿与暂存图标管理、
//!   `Render` 入口；
//! - `common.rs`：跨文件共享的渲染原料（调色板、标签、卡片、图标渲染、
//!   关键词校验等自由函数与别名）；
//! - `view_engines.rs`：搜索引擎分页（列表 + 新增表单）；
//! - `view_sites.rs`：网站分页（按分类分组 + 单行编辑 + 新增表单）；
//! - `view_categories.rs`：分类管理分页（列表 + 新增表单）。
//!
//! 本文件末尾是管理界面工厂与 `register` 注册入口。

mod common;
mod view;
mod view_categories;
mod view_engines;
mod view_sites;

use view::ManagerView;

use std::sync::Arc;

use flick_builtins::web_favorite::{PLUGIN_ID, SETTINGS_SURFACE_ID, shared_slot};
use flick_plugin_ui_gpui::{NativeSurface, NativeSurfaceFactory, NativeSurfaceInit};
use gpui_kit::{App, AppContext};

use self::common::{Palette, sync_component_theme};

/// 管理界面工厂。
struct ManagerFactory;

impl NativeSurfaceFactory for ManagerFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        // 创建时同步一次 gpui-component 全局 Theme，保证首帧组件配色正确
        //（宿主可能从未切过主题，全局 Theme 还停在默认值）。
        sync_component_theme(init.theme_snapshot, cx);
        let palette = Palette::from_snapshot(init.theme_snapshot);
        let entity = cx.new(|_cx| ManagerView::new(palette, shared_slot()));
        let weak = entity.downgrade();
        let mut surface = NativeSurface::new(entity.into());
        surface.apply_theme = Some(Box::new(move |cx, theme, _style| {
            // 先同步 gpui-component 全局 Theme（组件底色/强调色随主题走），
            // 再刷新自己的调色板。
            sync_component_theme(theme, cx);
            let palette = Palette::from_snapshot(theme);
            let _ = weak.update(cx, |this, cx| {
                this.palette = palette;
                cx.notify();
            });
        }));
        surface
    }
}

/// 注册管理界面（`settings_surface: true`，设置页会出现「打开设置界面」）。
pub fn register(registry: &mut flick_plugin_ui::NativeSurfaceRegistry) {
    flick_plugin_ui_gpui::register_factory(
        registry,
        PLUGIN_ID,
        SETTINGS_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "网页收藏".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: true,
        },
        Arc::new(ManagerFactory),
    );
}
