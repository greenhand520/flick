//! 「特殊符号」插件的原生自绘界面（基于 gpui-kit）。
//!
//! 配色与卡片容器在 `symbol_shared`（与已独立的 Emoji 视图共用）。按分类
//! 以表格展示可复制字符，点击复制。

use std::sync::Arc;

use flick_builtins::symbol::symbol_data::SYMBOL_GROUPS;
use flick_builtins::symbol::symbol_fonts;
use flick_builtins::symbol::{PLUGIN_ID, SYMBOL_SURFACE_ID};
use flick_plugin_ui_gpui::col;
use flick_plugin_ui_gpui::{NativeSurface, NativeSurfaceFactory, NativeSurfaceInit};
use gpui_kit::*;

use crate::recent::{load_recent, push_recent, save_recent};
use crate::symbol_shared::{
    Palette, SYMBOL_RECENT_KEY, SYMBOL_RECENT_LIMIT, card, item_family, txt, txt_family,
};

struct SymbolView {
    /// 当前主题色板（来自宿主 ThemeSnapshot）。
    palette: Palette,
    /// 当前系统可用的字体族集合（用于校验符号字体是否已安装）。
    available_fonts: std::collections::HashSet<String>,
    /// 当前分类下标。
    group: usize,
    /// 最近一次复制的符号。
    copied: Option<String>,
    /// 当前分类每页展示的符号数量。
    page: usize,
    /// 最近使用的符号（最新在前）。
    recent: Vec<String>,
    /// 插件私有数据存储（由宿主注入，缺失时仅内存保留）。
    data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
}

impl SymbolView {
    /// 创建视图。
    fn new(
        palette: Palette,
        available_fonts: std::collections::HashSet<String>,
        data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    ) -> Self {
        let recent = load_recent(data.as_ref(), PLUGIN_ID, SYMBOL_RECENT_KEY);
        Self {
            palette,
            available_fonts,
            group: 0,
            copied: None,
            page: 0,
            recent,
            data,
        }
    }
}

impl Render for SymbolView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        if self.group >= SYMBOL_GROUPS.len() {
            self.group = 0;
        }
        let (group_name, items) = SYMBOL_GROUPS[self.group];

        // 分类标签只显示名称；固定宽度使每行正好 10 个，便于整齐排布。
        let mut tabs = div().flex().flex_row().flex_wrap().gap(px(4.0)).w_full();
        for (gi, (name, _list)) in SYMBOL_GROUPS.iter().enumerate() {
            let active = gi == self.group;
            let chip = div()
                .id(format!("symbol-tab-{gi}"))
                .flex()
                .items_center()
                .justify_center()
                .w(px(66.0))
                .py(px(5.0))
                .rounded(px(9.0))
                .bg(col(if active { p.accent } else { p.track }))
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .child(txt(
                    (*name).to_string(),
                    12.0,
                    if active { (255, 255, 255, 255) } else { p.text },
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.group = gi;
                        this.page = 0;
                        this.copied = None;
                        cx.notify();
                    }),
                );
            tabs = tabs.child(chip);
        }
        let tab_card = card(&p)
            .w_full()
            .child(tabs)
            .child(
                // 数据来源说明：点击在新窗口打开 lddgo 符号页。
                div()
                    .id("symbol-source-note")
                    .w_full()
                    .pt(px(4.0))
                    .text_size(px(10.0))
                    .text_color(col(p.muted))
                    .cursor_pointer()
                    .hover(|s| s.text_color(col(p.accent)))
                    .child("特殊符号来源 lddgo 更多符号点击访问 https://www.lddgo.net/common/symbol#punctuationSymbols")
                    .on_mouse_down(MouseButton::Left, |_ev, _window, _cx| {
                        let _ = flick_platform::open_url(
                            "https://www.lddgo.net/common/symbol#punctuationSymbols",
                        );
                    }),
            );

        // 过滤掉没有任何已安装字体覆盖的符号：它们既显示为豆腐块，又会触发
        // 平台字体回退把大量系统字体载入内存。
        let visible: Vec<(&str, &'static str)> = items
            .iter()
            .filter_map(|sym| item_family(sym, &self.available_fonts).map(|family| (*sym, family)))
            .collect();
        // if visible.len() != items.len() {
        // }

        // 符号网格；变音符号等组合字符使用虚线圆占位以便可见。
        // 分页渲染：特殊符号每行 14 个，每页 10 行共 140 个，避免一次性构建过多元素。
        const PAGE_SIZE: usize = 140;
        let page_count = ((visible.len() + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
        if self.page >= page_count {
            self.page = page_count - 1;
        }
        let start = self.page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(visible.len());
        // 居中对齐：铺满一行时首尾与卡片边缘的距离保持一致。
        let mut grid = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(6.0))
            .w_full();
        for (idx, (sym, family)) in visible.iter().enumerate().take(end).skip(start) {
            let copy_sym = (*sym).to_string();
            // 变音符号等组合字符需要一个虚线圆占位才可见；仅当该字体族同样覆盖
            // 占位符时才添加，否则单独渲染组合字符。
            let display = if group_name == "变音符号"
                && symbol_fonts::family_for('\u{25CC}') == Some(*family)
            {
                format!("\u{25CC}{sym}")
            } else {
                (*sym).to_string()
            };
            grid = grid.child(
                div()
                    .id(format!("symbol-copy-{idx}"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.0))
                    .h(px(46.0))
                    .rounded(px(9.0))
                    .bg(col(p.card))
                    .border_1()
                    .border_color(col(p.border))
                    .cursor_pointer()
                    .hover(|s| s.bg(col(p.track)))
                    .child(txt_family(display, 22.0, p.text, family))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_sym.clone()));
                            this.copied = Some(copy_sym.clone());
                            push_recent(&mut this.recent, copy_sym.clone(), SYMBOL_RECENT_LIMIT);
                            save_recent(
                                this.data.as_ref(),
                                PLUGIN_ID,
                                SYMBOL_RECENT_KEY,
                                &this.recent,
                            );
                            cx.notify();
                        }),
                    ),
            );
        }

        // 顶部提示行：左侧当前分类与数量，右侧复制提示 / 已复制状态。
        let status = self
            .copied
            .as_ref()
            .map(|_| "已复制".to_string())
            .unwrap_or_else(|| "点击符号复制".to_string());
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .child(txt(
                format!("{group_name} · {} 个", visible.len()),
                12.0,
                p.muted,
            ))
            .child(txt(status, 11.0, p.muted));

        let mut content = card(&p).w_full().child(header).child(grid);
        if page_count > 1 {
            let prev = div()
                .id("symbol-prev")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(col(if self.page > 0 { p.track } else { p.card }))
                .cursor_pointer()
                .child(txt("上一页", 11.0, p.text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.page = this.page.saturating_sub(1);
                        this.copied = None;
                        cx.notify();
                    }),
                );
            let next = div()
                .id("symbol-next")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(col(if self.page + 1 < page_count {
                    p.track
                } else {
                    p.card
                }))
                .cursor_pointer()
                .child(txt("下一页", 11.0, p.text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        if this.page + 1 < page_count {
                            this.page += 1;
                            this.copied = None;
                            cx.notify();
                        }
                    }),
                );
            content = content.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(14.0))
                    .w_full()
                    .child(prev)
                    .child(txt(
                        format!("第 {} / {} 页", self.page + 1, page_count),
                        11.0,
                        p.muted,
                    ))
                    .child(next),
            );
        }

        // 最近使用：只在有记录时显示，点击直接复制并更新 MRU。
        let has_recent = !self.recent.is_empty();
        let mut recent_card = card(&p).w_full();
        if has_recent {
            let recent_head = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(txt("最近使用", 11.0, p.muted))
                .child(
                    div()
                        .id("symbol-recent-clear")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(8.0))
                        .bg(col(p.track))
                        .cursor_pointer()
                        .child(txt("清除", 10.0, p.muted))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, _window, cx| {
                                this.recent.clear();
                                if let Some(store) = this.data.as_ref() {
                                    let _ = store.delete(PLUGIN_ID, SYMBOL_RECENT_KEY);
                                }
                                this.copied = None;
                                cx.notify();
                            }),
                        ),
                );
            let mut recent_row = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .w_full();
            for (ri, value) in self.recent.iter().cloned().enumerate() {
                let chip_value = value.clone();
                // 与网格使用相同的字体覆盖策略，避免最近使用项回退成豆腐块。
                let family = item_family(&value, &self.available_fonts).unwrap_or("");
                recent_row = recent_row.child(
                    div()
                        .id(format!("symbol-recent-{ri}"))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(9.0))
                        .bg(col(p.track))
                        .cursor_pointer()
                        .child(txt_family(value, 16.0, p.text, family))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    chip_value.clone(),
                                ));
                                this.copied = Some(chip_value.clone());
                                push_recent(
                                    &mut this.recent,
                                    chip_value.clone(),
                                    SYMBOL_RECENT_LIMIT,
                                );
                                save_recent(
                                    this.data.as_ref(),
                                    PLUGIN_ID,
                                    SYMBOL_RECENT_KEY,
                                    &this.recent,
                                );
                                cx.notify();
                            }),
                        ),
                );
            }
            recent_card = recent_card.child(recent_head).child(recent_row);
        }

        let mut root = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .w_full()
            .p(px(6.0))
            .bg(col(p.bg))
            .child(tab_card);
        if has_recent {
            root = root.child(recent_card);
        }
        root.child(content)
    }
}

/// 特殊符号原生视图工厂。
pub struct SymbolFactory;

impl NativeSurfaceFactory for SymbolFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        let palette = Palette::from_snapshot(init.theme_snapshot);
        // 预先读取系统可用字体族，供符号页按覆盖关系显式指定字体，避免回退扫描。
        let available_fonts: std::collections::HashSet<String> =
            cx.text_system().all_font_names().into_iter().collect();
        let entity = cx.new(|_cx| SymbolView::new(palette, available_fonts, init.data.clone()));
        let weak = entity.downgrade();
        let mut surface = NativeSurface::new(entity.into());
        surface.apply_theme = Some(Box::new(move |cx, theme, _style| {
            let palette = Palette::from_snapshot(theme);
            let _ = weak.update(cx, |this, cx| {
                this.palette = palette;
                cx.notify();
            });
        }));
        surface
    }
}

/// 向宿主注册本插件的原生视图工厂。
pub fn register(registry: &mut flick_plugin_ui::NativeSurfaceRegistry) {
    flick_plugin_ui_gpui::register_factory(
        registry,
        PLUGIN_ID,
        SYMBOL_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "特殊符号".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: false,
        },
        Arc::new(SymbolFactory),
    );
}


#[cfg(test)]
mod symbol_font_dispatch_tests {
    use super::item_family;
    use std::collections::HashSet;

    #[test]
    fn item_family_requires_single_char_and_installed_font() {
        let empty = HashSet::new();
        assert_eq!(item_family("。", &empty), None);

        let mut installed = HashSet::new();
        installed.insert("Noto Sans CJK SC".to_string());
        assert_eq!(item_family("。", &installed), Some("Noto Sans CJK SC"));
        assert_eq!(item_family("0\u{FE0F}\u{20E3}", &installed), None);
        assert_eq!(item_family("\u{1D127}", &installed), None);
    }
}
