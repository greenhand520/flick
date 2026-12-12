//! Surface 模式：面板内打开插件 Surface 时的内容区渲染。
//!
//! 与 [`super::search_mode`] 互斥——`opened_surface()` 存在时走这里。共用部分
//! （overlay 根、卡片、输入行、附件 chip）由 `view.rs` 渲染，本文件只负责
//! 搜索行以下的区域：
//!
//! 1. 交互错误提示（红色，显示在内容区顶部）；
//! 2. 原生 Surface 内容区（插件自绘、自行滚动），或在未注册原生工厂时显示不可用提示；
//! 3. 插件声明了 `footer` 时，内容区之下再追加一条三格底栏。

use super::{PanelLayout, PanelView};
use crate::theme;
use crate::theme::Metrics;
use flick_plugin_ui_gpui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;

impl PanelView {
    /// 在已搭好的卡片上追加 Surface 内容区，返回完整面板。
    ///
    /// 内容区就是共享库里的 `DetachedSurfaceView` 实体——独立窗口显示的也是它，
    /// 排版、搜索框接管、底栏三格全由那一份代码负责。这里只补面板特有的一行
    /// 错误提示，以及「还没建出来」的占位。
    pub(crate) fn render_surface_mode(
        &mut self,
        _layout: &PanelLayout,
        ui: &theme::UiTheme,
        mut panel: gpui_kit::Stateful<gpui_kit::Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let surface = self.resolve_native_surface(window, cx);
        let metrics = self.metrics_snapshot;
        panel = panel.child(self.render_surface_body(ui, surface, &metrics, cx));
        panel
    }

    /// Surface 内容区：错误提示 + 共享视图（或不可用提示）。
    fn render_surface_body(
        &mut self,
        ui: &theme::UiTheme,
        surface: Option<Entity<flick_plugin_ui_gpui::DetachedSurfaceView>>,
        metrics: &Metrics,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div().w_full().flex().flex_col().min_h(px(0.0));
        // 交互失败的错误提示（红色）显示在 Surface 顶部。
        if let Some(err) = self.panel_state.surface_error().map(str::to_owned) {
            body = body.child(
                div()
                    .w_full()
                    .pt(px(metrics.content_gap))
                    .text_color(col((220, 53, 69, 255)))
                    .child(Label::new(err)),
            );
        }
        match surface {
            // 面板高度已由 `desired_size` 按视口给足，内容区再 `flex_1` 占满剩余
            // 高度；滚动与底栏都在共享视图内部，这里不再套一层滚动容器。
            Some(view) => body.child(
                div()
                    .id("flick-native-surface")
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    // 插件自绘区域与搜索框共用圆角，并统一底色，
                    // 避免插件内部不透明背景在圆角处露出直角。
                    .rounded(px(metrics.radius_card))
                    .overflow_hidden()
                    .bg(col(ui.panel_bg))
                    .child(view),
            ),
            // 没有原生工厂时不再回退声明式渲染：统一显示不可用提示。
            None => body.child(
                div()
                    .id("flick-surface-unavailable")
                    .w_full()
                    .min_h(px(120.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(metrics.radius_card))
                    .bg(col(ui.panel_bg))
                    .text_color(col(ui.text))
                    .child(Label::new("页面不可用")),
            ),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 不 `use super::*`：父模块的 `use gpui_kit::*;` 会把 gpui 的 `test` 宏带进
    // 作用域（同 `view::footer` / `view::detached` 的注释）。
    fn open(footer: bool) -> flick_domain::SurfaceOpen {
        flick_domain::SurfaceOpen {
            surface_id: "page".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            needs_search: false,
            plugin_id: None,
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            rendered_by_plugin: false,
            geometry: None,
            footer,
        }
    }

    /// 底栏可见性只来自插件声明：`SurfaceOpen.footer` 是唯一来源。
    #[test]
    fn footer_visibility_follows_declaration() {
        assert!(open(true).footer);
        assert!(!open(false).footer);
    }

    /// 底栏内容属于当前 Surface：切走时 `release_native_surface` 会清空它。
    #[test]
    fn footer_state_starts_empty_and_clears() {
        let mut footer = flick_plugin_protocol::footer::SurfaceFooter::default();
        assert!(footer.is_empty());
        footer.status = Some(flick_plugin_protocol::footer::FooterSlot::info("3 个结果"));
        assert!(!footer.is_empty());
        footer.clear();
        assert!(footer.is_empty());
    }
}
