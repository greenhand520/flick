//! Emoji 表情插件的原生自绘界面（基于 gpui-kit）。
//!
//! 从「符号表情」里独立出来：Emoji 已成为 `plugins/flick-plugin-emoji` 插件，
//! 与特殊符号不再同属一个插件。配色与卡片等共用部件在 `symbol_shared`。

use std::sync::Arc;

use flick_plugin_emoji::emoji_data::{EMOJI_GROUPS, EmojiDef, VarKind};
use flick_plugin_emoji::PLUGIN_ID;
use flick_plugin_ui_gpui::col;
use flick_plugin_ui_gpui::{NativeSurface, NativeSurfaceFactory, NativeSurfaceInit};
use gpui_kit::*;

use crate::recent::{load_recent, push_recent, save_recent};
use crate::symbol_shared::{COLOR_EMOJI_READY, Palette, Rgba8, card, txt};

/// Emoji 最近使用容量。
const EMOJI_RECENT_LIMIT: usize = 15;
/// Emoji 最近使用的存储键。
///
/// 键名沿用内置时期的写法：插件 id 已拆成 `flick.builtin.symbol.emoji`，但
/// 数据仍存在旧 id 下，老用户的最近使用不会清空。
const EMOJI_RECENT_KEY: &str = "recent.emoji";
/// 最近使用列表写在旧插件 id 下，见 `EMOJI_RECENT_KEY` 的说明。
const EMOJI_RECENT_OWNER: &str = "flick.builtin.symbol";

/// 实际使用的 Emoji 字体族名。默认按是否成功注入 Noto 决定，
/// 也可由 `FLICK_EMOJI_FAMILY` 覆盖（用于内存诊断时切换矢量字体做 A/B 对比）。
static EMOJI_FAMILY_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 探测可用的 Emoji 彩色字体族；Noto 不可用时退回 Segoe。
fn emoji_font_family() -> &'static str {
    if let Some(name) = EMOJI_FAMILY_NAME.get() {
        return name.as_str();
    }
    if COLOR_EMOJI_READY.get().copied().unwrap_or(false) {
        "Noto Color Emoji"
    } else {
        "Segoe UI Emoji"
    }
}

/// 读取并修补系统 Noto Color Emoji，使其能通过 GPUI 的 `m` 字形检查。
fn ensure_color_emoji_font(cx: &App) -> bool {
    *COLOR_EMOJI_READY.get_or_init(|| {
        // 诊断用：`FLICK_EMOJI_FONT` 指定字体文件时优先加载它（配合 `FLICK_EMOJI_FAMILY`
        // 指定族名），用于比较位图 Emoji 字体与矢量 Emoji 字体的内存差异。
        if let Ok(path) = std::env::var("FLICK_EMOJI_FONT") {
            if let Ok(bytes) = std::fs::read(&path) {
                let family = std::env::var("FLICK_EMOJI_FAMILY")
                    .unwrap_or_else(|_| "Segoe UI Emoji".to_string());
                if cx
                    .text_system()
                    .add_fonts(vec![std::borrow::Cow::Owned(bytes)])
                    .is_ok()
                {
                    let _ = EMOJI_FAMILY_NAME.set(family);
                    return true;
                }
            }
        }
        for path in [
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
        ] {
            let Ok(mut bytes) = std::fs::read(path) else {
                continue;
            };
            if !patch_noto_emoji_cmap(&mut bytes) {
                continue;
            }
            if cx
                .text_system()
                .add_fonts(vec![std::borrow::Cow::Owned(bytes)])
                .is_ok()
            {
                return true;
            }
        }
        false
    })
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) -> bool {
    let Some(slot) = bytes.get_mut(offset..offset + 4) else {
        return false;
    };
    slot.copy_from_slice(&value.to_be_bytes());
    true
}

/// 只在 Noto Color Emoji 的 cmap(format 12) 中扩展数字字符组 `0x30..0x39`
/// 到 `0x30..0x6d`，让 `charmap().map('m')` 返回一个合法 glyph id。
///
/// 不改字体表长度、不新增表，避免破坏原始彩色位图数据。
fn patch_noto_emoji_cmap(bytes: &mut [u8]) -> bool {
    fn inner(bytes: &mut [u8]) -> Option<()> {
        if bytes.get(0..4)? != b"\0\x01\0\0" {
            return None;
        }
        let table_count = read_u16(bytes, 4)? as usize;
        let mut cmap_offset = None;
        for i in 0..table_count {
            let record = 12 + 16 * i;
            if bytes.get(record..record + 4)? == b"cmap" {
                cmap_offset = Some(read_u32(bytes, record + 8)? as usize);
                break;
            }
        }
        let cmap = cmap_offset?;
        let subtable_count = read_u16(bytes, cmap + 2)? as usize;
        for i in 0..subtable_count {
            let record = cmap + 4 + 8 * i;
            let sub_offset = read_u32(bytes, record + 4)? as usize;
            let sub = cmap + sub_offset;
            if read_u16(bytes, sub)? != 12 {
                continue;
            }
            let group_count = read_u32(bytes, sub + 12)? as usize;
            let groups = sub + 16;
            for g in 0..group_count {
                let group = groups + 12 * g;
                let start = read_u32(bytes, group)?;
                let end = read_u32(bytes, group + 4)?;
                if start == 0x30 && end == 0x39 {
                    // 只为通过 GPUI 的字体面检测；emoji 文本不会渲染这些字符。
                    if write_u32(bytes, group + 4, 0x6d) {
                        return Some(());
                    }
                }
            }
        }
        None
    }
    inner(bytes).is_some()
}

/// 创建一行文本。

fn emoji_txt(s: impl Into<String>, size: f32, color: Rgba8) -> AnyElement {
    let text = s.into();
    let len = text.len();
    // 除了在父容器上声明字体，还对整段文本做显式 font_family override：
    // GPUI 的 StyledText 默认取 window.text_style()，仅设置 Label 的样式时
    // 某些路径仍会回退到无彩色字形的字体。
    let family = emoji_font_family();
    div()
        .font_family(family)
        .text_size(px(size))
        .text_color(col(color))
        .child(
            StyledText::new(text)
                .with_font_family_overrides(vec![(0..len, SharedString::from(family))]),
        )
        .into_any_element()
}

/// 标准卡片容器。


/// 生成某一 Emoji 条目的全部变体（名称, 字符）。

fn variants_for(item: &EmojiDef) -> Vec<(String, String)> {
    match item.var {
        VarKind::None => Vec::new(),
        VarKind::Skin => {
            let mut out = vec![("默认".to_string(), item.ch.to_string())];
            for (label, tone) in [
                ("浅", "\u{1F3FB}"),
                ("中浅", "\u{1F3FC}"),
                ("中", "\u{1F3FD}"),
                ("中深", "\u{1F3FE}"),
                ("深", "\u{1F3FF}"),
            ] {
                out.push((label.to_string(), format!("{}{}", item.ch, tone)));
            }
            out
        }
        VarKind::Hearts => vec![
            ("红".into(), "❤️".into()),
            ("橙".into(), "🧡".into()),
            ("黄".into(), "💛".into()),
            ("绿".into(), "💚".into()),
            ("蓝".into(), "💙".into()),
            ("紫".into(), "💜".into()),
            ("棕".into(), "🤎".into()),
            ("黑".into(), "🖤".into()),
            ("白".into(), "🤍".into()),
        ],
        VarKind::Circles => vec![
            ("红".into(), "🔴".into()),
            ("橙".into(), "🟠".into()),
            ("黄".into(), "🟡".into()),
            ("绿".into(), "🟢".into()),
            ("蓝".into(), "🔵".into()),
            ("紫".into(), "🟣".into()),
            ("棕".into(), "🟤".into()),
            ("黑".into(), "⚫".into()),
            ("白".into(), "⚪".into()),
        ],
        VarKind::Squares => vec![
            ("红".into(), "🟥".into()),
            ("橙".into(), "🟧".into()),
            ("黄".into(), "🟨".into()),
            ("绿".into(), "🟩".into()),
            ("蓝".into(), "🟦".into()),
            ("紫".into(), "🟪".into()),
            ("棕".into(), "🟫".into()),
            ("黑".into(), "⬛".into()),
            ("白".into(), "⬜".into()),
        ],
        VarKind::Diamonds => vec![
            ("橙".into(), "🔶".into()),
            ("蓝".into(), "🔷".into()),
            ("小橙".into(), "🔸".into()),
            ("小蓝".into(), "🔹".into()),
        ],
        VarKind::Triangles => vec![("红".into(), "🔺".into()), ("红下".into(), "🔻".into())],
    }
}

/// Emoji 原生视图。

struct EmojiView {
    /// 当前主题色板（来自宿主 ThemeSnapshot）。
    palette: Palette,
    /// 当前分类下标。
    group: usize,
    /// 当前分类每个条目的变体选择下标。
    selected: Vec<usize>,
    /// 当前展开变体下拉的条目下标。
    variant_open: Option<usize>,
    /// 最近一次复制的提示文本。
    copied: Option<String>,
    /// 当前分类每页展示的条目数（分页渲染，避免一次性构建过多元素）。
    page: usize,
    /// 最近使用的 Emoji（最新在前）。
    recent: Vec<String>,
    /// 插件私有数据存储（由宿主注入，缺失时仅内存保留）。
    data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
}

impl EmojiView {
    /// 创建视图。
    fn new(
        palette: Palette,
        data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    ) -> Self {
        let group = 0;
        let selected = vec![0; EMOJI_GROUPS[group].1.len()];
        let recent = load_recent(data.as_ref(), EMOJI_RECENT_OWNER, EMOJI_RECENT_KEY);
        Self {
            palette,
            group,
            selected,
            variant_open: None,
            copied: None,
            page: 0,
            recent,
            data,
        }
    }

    /// 当前展示的字符（考虑变体选择）。
    fn shown_char(&self, item: &EmojiDef, idx: usize) -> String {
        let variants = variants_for(item);
        let choice = self.selected.get(idx).copied().unwrap_or(0);
        variants
            .get(choice)
            .map(|(_, ch)| ch.clone())
            .unwrap_or_else(|| item.ch.to_string())
    }
}

impl Render for EmojiView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        if self.group >= EMOJI_GROUPS.len() {
            self.group = 0;
        }
        let (group_name, items) = EMOJI_GROUPS[self.group];
        if self.selected.len() != items.len() {
            self.selected = vec![0; items.len()];
        }

        // 顶部：分类切换标签；文字后附带该分类的第一个 Emoji。
        let mut tabs = div().flex().flex_row().gap(px(4.0)).w_full();
        for (gi, (name, list)) in EMOJI_GROUPS.iter().enumerate() {
            let active = gi == self.group;
            let first = list.first().map(|item| item.ch).unwrap_or("");
            let chip = div()
                .id(format!("emoji-tab-{gi}"))
                .px(px(7.0))
                .py(px(5.0))
                .rounded(px(9.0))
                .bg(col(if active { p.accent } else { p.track }))
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .child(txt(
                    format!("{name} {first}"),
                    12.0,
                    if active { (255, 255, 255, 255) } else { p.text },
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.group = gi;
                        this.selected = vec![0; EMOJI_GROUPS[gi].1.len()];
                        this.variant_open = None;
                        this.page = 0;
                        this.copied = None;
                        cx.notify();
                    }),
                );
            tabs = tabs.child(chip);
        }
        let tab_card = card(&p).w_full().child(tabs);

        // 变体下拉：选中带变体条目时，在标签下方展开一行颜色/肤色选项。
        let mut variant_bar = div().flex().flex_row().items_center().gap(px(8.0)).w_full();
        let mut has_variant_bar = false;
        if let Some(open) = self.variant_open {
            if let Some(item) = items.get(open) {
                let variants = variants_for(item);
                if !variants.is_empty() {
                    has_variant_bar = true;
                    variant_bar = variant_bar.child(txt("变体", 11.0, p.muted));
                    let selected = self.selected.get(open).copied().unwrap_or(0);
                    for (vi, (label, ch)) in variants.iter().enumerate() {
                        let active = vi == selected;
                        variant_bar = variant_bar.child(
                            div()
                                .id(format!("emoji-variant-{open}-{vi}"))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(8.0))
                                .bg(col(if active { p.accent } else { p.track }))
                                .cursor_pointer()
                                .child(emoji_txt(ch.clone(), 16.0, p.text))
                                .child(txt(
                                    label.clone(),
                                    10.0,
                                    if active {
                                        (255, 255, 255, 255)
                                    } else {
                                        p.muted
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _window, cx| {
                                        if let Some(slot) = this.selected.get_mut(open) {
                                            *slot = vi;
                                        }
                                        this.variant_open = None;
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }
            }
        }

        // 分页渲染：Emoji 每行 11 个，每页 12 行共 132 个，避免一次性构建过多元素。
        const PAGE_SIZE: usize = 132;
        let page_count = ((items.len() + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
        if self.page >= page_count {
            self.page = page_count - 1;
        }
        let start = self.page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(items.len());
        // 居中对齐：铺满一行时首尾与卡片边缘的距离保持一致。
        let mut grid = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(8.0))
            .w_full();
        for idx in start..end {
            let item = &items[idx];
            let variants = variants_for(item);
            let has_variant = !variants.is_empty();
            let ch = self.shown_char(item, idx);
            let display = if self.copied.as_deref() == Some(ch.as_str()) {
                format!("{ch}✓")
            } else {
                ch.clone()
            };
            let copy_ch = ch.clone();

            let mut cell = div()
                .id(format!("emoji-cell-{idx}"))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .w(px(54.0))
                .h(px(64.0))
                .rounded(px(10.0))
                .bg(col(p.card))
                .border_1()
                .border_color(col(p.border))
                .overflow_hidden()
                // 悬停高亮放在外层圆角容器上，保证高亮形状与圆角边框一致。
                .hover(|s| s.bg(col(p.track)));
            cell = cell.child(
                div()
                    .id(format!("emoji-copy-{idx}"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(46.0))
                    .cursor_pointer()
                    .child(emoji_txt(display, 24.0, p.text))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_ch.clone()));
                            this.copied = Some(copy_ch.clone());
                            push_recent(&mut this.recent, copy_ch.clone(), EMOJI_RECENT_LIMIT);
                            save_recent(
                                this.data.as_ref(),
                                EMOJI_RECENT_OWNER,
                                EMOJI_RECENT_KEY,
                                &this.recent,
                            );
                            cx.notify();
                        }),
                    ),
            );
            if has_variant {
                cell = cell.child(
                    div()
                        .id(format!("emoji-variant-toggle-{idx}"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(px(16.0))
                        .cursor_pointer()
                        .child(txt("▾", 9.0, p.muted))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.variant_open = if this.variant_open == Some(idx) {
                                    None
                                } else {
                                    Some(idx)
                                };
                                cx.notify();
                            }),
                        ),
                );
            } else {
                cell = cell.child(div().h(px(16.0)));
            }
            grid = grid.child(cell);
        }

        // 顶部提示行：左侧当前分类与数量，右侧复制提示 / 已复制状态。
        let status = self
            .copied
            .as_ref()
            .map(|_| "已复制".to_string())
            .unwrap_or_else(|| "点击表情复制；▾ 可切换颜色 / 肤色".to_string());
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .child(txt(
                format!("{group_name} · {} 个", items.len()),
                12.0,
                p.muted,
            ))
            .child(txt(status, 11.0, p.muted));

        let mut content = card(&p).w_full().child(header).child(grid);
        if page_count > 1 {
            let prev = div()
                .id("emoji-prev")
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
                .id("emoji-next")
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
                        .id("emoji-recent-clear")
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
                                    let _ = store.delete(EMOJI_RECENT_OWNER, EMOJI_RECENT_KEY);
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
                recent_row = recent_row.child(
                    div()
                        .id(format!("emoji-recent-{ri}"))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(9.0))
                        .bg(col(p.track))
                        .cursor_pointer()
                        .child(emoji_txt(value, 17.0, p.text))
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
                                    EMOJI_RECENT_LIMIT,
                                );
                                save_recent(
                                    this.data.as_ref(),
                                    EMOJI_RECENT_OWNER,
                                    EMOJI_RECENT_KEY,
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
        // 变体选择条只在展开时占位；否则空 Div 会让最近使用卡片与内容卡片之间
        // 多出一个 gap，看起来上下间距不一致。
        if has_variant_bar {
            root = root.child(variant_bar);
        }
        root.child(content)
    }
}

/// 特殊符号原生视图。

pub struct EmojiFactory;

impl NativeSurfaceFactory for EmojiFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        // 在创建视图前注入修补后的 Noto Color Emoji，保证首帧就能彩色渲染。
        ensure_color_emoji_font(cx);
        let palette = Palette::from_snapshot(init.theme_snapshot);
        let entity = cx.new(|_cx| EmojiView::new(palette, init.data.clone()));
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

/// 特殊符号原生视图工厂。

/// Emoji Surface id。
///
/// 与 `flick_plugin_emoji::EMOJI_SURFACE_ID` 同值；gui 侧要登记原生视图，
/// 用它作为注册表键。
pub const EMOJI_SURFACE_ID: &str = "emoji";

/// 向宿主注册 Emoji 的原生视图工厂。
pub fn register(registry: &mut flick_plugin_surface::NativeSurfaceRegistry) {
    registry.register(
        PLUGIN_ID,
        EMOJI_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "Emoji".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            footer: false,
            settings_surface: false,
        },
        Arc::new(EmojiFactory),
    );
}
