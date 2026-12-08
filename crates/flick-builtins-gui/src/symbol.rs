//! 「符号表情」插件的原生自绘界面（基于 gpui-kit）。
//!
//! 配色与主机信息插件保持一致：暗色 / 亮色两套语义 token，卡片圆角与间距
//! 复用同一套数值。Emoji 与特殊符号均以表格网格展示，点击复制；带颜色或
//! 肤色变体的 Emoji 额外提供一个小下拉选择变体。

use std::sync::Arc;

use flick_builtins::symbol::emoji_data::{EMOJI_GROUPS, EmojiDef, VarKind};
use flick_builtins::symbol::symbol_data::SYMBOL_GROUPS;
use flick_builtins::symbol::symbol_fonts;
use flick_builtins::symbol::{EMOJI_SURFACE_ID, PLUGIN_ID, SYMBOL_SURFACE_ID};
use flick_ui::native::{
    NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, NativeSurfaceRegistry,
};
use flick_ui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::recent::{load_recent, push_recent, save_recent};

/// 由 RGBA 四元组构成的颜色别名。
type Rgba8 = (u8, u8, u8, u8);

/// Emoji 最近使用容量。
const EMOJI_RECENT_LIMIT: usize = 15;
/// 特殊符号最近使用容量。
const SYMBOL_RECENT_LIMIT: usize = 15;
/// Emoji 最近使用的存储键。
const EMOJI_RECENT_KEY: &str = "recent.emoji";
/// 特殊符号最近使用的存储键。
const SYMBOL_RECENT_KEY: &str = "recent.symbol";

/// 语义配色面板（与主机信息插件一致）。
#[derive(Clone, Copy)]
struct Palette {
    /// 页面背景。
    bg: Rgba8,
    /// 卡片背景。
    card: Rgba8,
    /// 主文本色。
    text: Rgba8,
    /// 次要文本色。
    muted: Rgba8,
    /// 边框色。
    border: Rgba8,
    /// 强调色。
    accent: Rgba8,
    /// 进度条 / 悬停轨道色。
    track: Rgba8,
}

impl Palette {
    /// 从宿主完整主题快照生成语义色板，插件不再维护自己的颜色常量。
    fn from_snapshot(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            bg: color(palette.panel_bg),
            card: color(palette.surface),
            text: color(palette.text),
            muted: color(palette.text_muted),
            border: color(palette.border),
            accent: color(palette.accent),
            track: color(palette.border),
        }
    }
}

/// 探测系统实际安装的 UI 无衬线字体族。
///
/// gpui-kit 的 `Label` 默认使用 `.SystemUIFont`，Linux 上并不存在该别名；
/// 带 `.font_weight(SEMIBOLD)` 时会因找不到匹配字重而反复输出
/// `failed to load font ... .SystemUIFont ...` 警告。这里用 `fc-match` 选一个
/// 真实存在的族，并由 `txt()` 显式设置，避免走 `.SystemUIFont`。
fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", "sans-serif"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                text.split(',')
                    .next()
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| "Noto Sans CJK SC".to_string())
    })
}

/// Emoji 彩色字体是否已成功加载。
///
/// GPUI 只把 postscript 名为 `NotoColorEmoji` 的字体当作 emoji 字体，并用
/// `Source::ColorOutline(0)` / `ColorBitmap` 渲染彩色字形；但它的 `load_family`
/// 又会跳过没有拉丁 `m` 字形的字体面。这里在首次打开 Emoji 页时给系统
/// Noto Color Emoji 打一个只改 cmap 的补丁（把 `m` 映射到已有字形），再注入
/// 字体系统，既保留彩色渲染又不触发字体匹配错误。
static COLOR_EMOJI_READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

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
fn txt(s: impl Into<String>, size: f32, color: Rgba8) -> Label {
    Label::new(s.into())
        .font_family(ui_font_family())
        .text_size(px(size))
        .text_color(col(color))
}

/// 使用指定字体族创建文本标签。
fn txt_family(s: impl Into<String>, size: f32, color: Rgba8, family: &'static str) -> Label {
    Label::new(s.into())
        .font_family(family)
        .text_size(px(size))
        .text_color(col(color))
}

/// 为单个字符挑选可用字体族；无覆盖或字体未安装时返回 `None`。
///
/// GPUI 的文本栈在遇到主字体缺字时会触发平台级字体回退，而一次回退会把
/// 系统中大量字体解析进内存（实测特殊符号页约 190MB）。所以这里对每个字符
/// 显式指定覆盖它的字体族，宁可少显示也绝不触发回退扫描。
fn symbol_family(ch: char, available: &std::collections::HashSet<String>) -> Option<&'static str> {
    match symbol_fonts::family_for(ch) {
        Some(family) if available.contains(family) => Some(family),
        _ => None,
    }
}

/// 计算一个符号条目应使用的字体族；仅单字符且字体可用时才返回。
///
/// 多字符组合（如键帽序列）直接交给 Emoji 页展示，避免逐字符回退。
fn item_family(item: &str, available: &std::collections::HashSet<String>) -> Option<&'static str> {
    let mut chars = item.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    symbol_family(first, available)
}

/// Emoji 文本：强制使用彩色 Emoji 字体。
///
/// 不指定字体时，GPUI 的字形回退可能先命中 DejaVu Sans 等字体的黑白线条
/// 字形。这里优先使用注入的 Noto Color Emoji（已做 cmap 补丁以通过 GPUI
/// 的 `m` 字形检查），不可用时退回 Segoe UI Emoji。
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
fn card(p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(14.0))
        .bg(col(p.card))
        .border_1()
        .border_color(col(p.border))
}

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
        let recent = load_recent(data.as_ref(), PLUGIN_ID, EMOJI_RECENT_KEY);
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
                    11.0,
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
        let tab_card = card(&p)
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(txt("Emoji 表情", 13.0, p.text).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(tabs);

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
                            push_recent(
                                &mut this.recent,
                                copy_ch.clone(),
                                EMOJI_RECENT_LIMIT,
                            );
                            save_recent(
                                this.data.as_ref(),
                                PLUGIN_ID,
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
                                    let _ = store.delete(PLUGIN_ID, EMOJI_RECENT_KEY);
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
                                    PLUGIN_ID,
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
                    10.0,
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
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(txt("特殊符号", 13.0, p.text).font_weight(FontWeight::SEMIBOLD)),
            )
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
                            push_recent(
                                &mut this.recent,
                                copy_sym.clone(),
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

/// Emoji 原生视图工厂。
pub struct EmojiFactory;

impl NativeSurfaceFactory for EmojiFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        // 在创建视图前注入修补后的 Noto Color Emoji，保证首帧就能彩色渲染。
        ensure_color_emoji_font(cx);
        let palette = Palette::from_snapshot(init.theme_snapshot);
        let entity = cx.new(|_cx| EmojiView::new(palette, init.data.clone()));
        let weak = entity.downgrade();
        let mut surface = NativeSurface::new(entity.into(), None);
        surface.apply_theme_snapshot = Some(Box::new(move |cx, theme, _style| {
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
pub struct SymbolFactory;

impl NativeSurfaceFactory for SymbolFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        let palette = Palette::from_snapshot(init.theme_snapshot);
        // 预先读取系统可用字体族，供符号页按覆盖关系显式指定字体，避免回退扫描。
        let available_fonts: std::collections::HashSet<String> =
            cx.text_system().all_font_names().into_iter().collect();
        let entity = cx.new(|_cx| SymbolView::new(palette, available_fonts, init.data.clone()));
        let weak = entity.downgrade();
        let mut surface = NativeSurface::new(entity.into(), None);
        surface.apply_theme_snapshot = Some(Box::new(move |cx, theme, _style| {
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
pub fn register(registry: &mut NativeSurfaceRegistry) {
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
        },
        Arc::new(EmojiFactory),
    );
    registry.register(
        PLUGIN_ID,
        SYMBOL_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "特殊符号".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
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
