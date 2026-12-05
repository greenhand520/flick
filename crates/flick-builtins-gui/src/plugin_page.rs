//! 插件页 (`flick.plugin.page`) 的原生实现：列出插件的贡献。

use std::sync::Arc;

use flick_domain::catalog::PluginContributions;
use flick_ui::native::{
    NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, NativeSurfaceRegistry,
};
use flick_ui::col;
use flick_ui::style::SurfaceStyle;
use gpui_kit::component::label::Label;
use gpui_kit::*;

/// 插件页中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRow {
    /// 行标题。
    pub title: String,
    /// 行副标题（通常是 id）。
    pub subtitle: Option<String>,
    /// 行类型。
    pub kind: RowKind,
}

/// 行类型（用于区分动作 / Provider / Surface）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// 动作。
    Action,
    /// 搜索 Provider。
    Provider,
    /// Surface。
    Surface,
}

/// 按查询词过滤贡献，生成插件页行。
pub fn build_rows(contributions: &PluginContributions, query: &str) -> Vec<PageRow> {
    let needle = query.trim().to_lowercase();
    let hit = |title: &str, id: &str| {
        needle.is_empty()
            || title.to_lowercase().contains(&needle)
            || id.to_lowercase().contains(&needle)
    };
    let mut rows = Vec::new();
    for action in &contributions.actions {
        let id = action.id.to_string();
        if hit(&action.title, &id) {
            rows.push(PageRow {
                title: action.title.clone(),
                subtitle: Some(id),
                kind: RowKind::Action,
            });
        }
    }
    for provider in &contributions.providers {
        let id = provider.id.clone();
        if hit(&provider.title, &id) {
            rows.push(PageRow {
                title: provider.title.clone(),
                subtitle: Some(id),
                kind: RowKind::Provider,
            });
        }
    }
    for surface in &contributions.surfaces {
        let id = surface.id.clone();
        if hit(&surface.title, &id) {
            rows.push(PageRow {
                title: surface.title.clone(),
                subtitle: Some(id),
                kind: RowKind::Surface,
            });
        }
    }
    rows
}

/// 插件页原生视图。
struct PluginPageView {
    /// 插件展示名。
    name: String,
    /// 插件作者。
    author: String,
    /// 当前过滤查询。
    query: String,
    /// 当前行。
    rows: Vec<PageRow>,
    /// 全量贡献（用于重新过滤）。
    contributions: PluginContributions,
    /// 样式快照。
    style: SurfaceStyle,
}

impl PluginPageView {
    /// 用最新查询重建行。
    fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.rows = build_rows(&self.contributions, &self.query);
    }

    /// 组装一行元素。
    fn row_element(&self, row: &PageRow) -> AnyElement {
        let mut item = div()
            .flex()
            .flex_col()
            .px(px(self.style.pad))
            .py(px(4.0))
            .child(Label::new(row.title.clone()).text_color(col(self.style.text)));
        if let Some(subtitle) = &row.subtitle {
            item = item.child(Label::new(subtitle.clone()).text_color(col(self.style.text_muted)));
        }
        item.into_any_element()
    }
}

impl Render for PluginPageView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .flex_col()
            .gap(px(self.style.row_gap))
            .child(Label::new(self.name.clone()).text_color(col(self.style.text)))
            .child(
                Label::new(format!("作者：{}", self.author))
                    .text_color(col(self.style.text_muted)),
            );
        let mut list = div().flex().flex_col().gap(px(self.style.row_gap));
        for row in &self.rows {
            list = list.child(self.row_element(row));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(self.style.section_gap))
            .child(header)
            .child(list)
    }
}

/// 插件页工厂。
struct PluginPageFactory;

impl NativeSurfaceFactory for PluginPageFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        // 优先从打开参数中读取贡献快照（由插件页动作序列化写入）。
        let contributions = init
            .params
            .get("contributions")
            .and_then(|json| serde_json::from_str::<PluginContributions>(json).ok())
            .or_else(|| {
                init.catalog
                    .and_then(|catalog| catalog.contributions(init.plugin_id))
            })
            .unwrap_or_else(|| PluginContributions {
                plugin_id: init.plugin_id.to_string(),
                ..PluginContributions::default()
            });
        let rows = build_rows(&contributions, "");
        let style = *init.style;
        let entity = cx.new(|_cx| PluginPageView {
            name: contributions.name.clone(),
            author: contributions.author.clone(),
            query: String::new(),
            rows,
            contributions,
            style,
        });
        let weak = entity.downgrade();
        NativeSurface::new(
            entity.into(),
            Some(Box::new(move |cx: &mut App, text: &str| {
                let _ = weak.update(cx, |this, cx| {
                    this.set_query(text);
                    cx.notify();
                });
            })),
        )
    }
}

/// 注册插件页原生工厂。
pub fn register(registry: &mut NativeSurfaceRegistry) {
    registry.register(
        "flick.builtin.plugin_page",
        flick_domain::catalog::PLUGIN_PAGE_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "插件页".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
        },
        Arc::new(PluginPageFactory),
    );
}
