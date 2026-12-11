//! Emoji 与特殊符号两个 Surface 共用的部件。
//!
//! 配色、字体、文本与卡片容器原本挤在 `symbol.rs` 里，两个视图各取所需；
//! Emoji 独立成插件后这份共用件跟着拆分出来，两个文件都从这里 import。

use flick_plugin_ui_gpui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;


/// 由 RGBA 四元组构成的颜色别名。
pub(crate) type Rgba8 = (u8, u8, u8, u8);

/// 特殊符号最近使用容量。
pub(crate) const SYMBOL_RECENT_LIMIT: usize = 15;
/// 特殊符号最近使用的存储键。
pub(crate) const SYMBOL_RECENT_KEY: &str = "recent.symbol";

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    /// 页面背景。
    pub(crate) bg: Rgba8,
    /// 卡片背景。
    pub(crate) card: Rgba8,
    /// 主文本色。
    pub(crate) text: Rgba8,
    /// 次要文本色。
    pub(crate) muted: Rgba8,
    /// 边框色。
    pub(crate) border: Rgba8,
    /// 强调色。
    pub(crate) accent: Rgba8,
    /// 进度条 / 悬停轨道色。
    pub(crate) track: Rgba8,
}

impl Palette {
    /// 从宿主完整主题快照生成语义色板，插件不再维护自己的颜色常量。
    pub(crate) fn from_snapshot(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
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
use flick_plugin_ui_gpui::ui_font_family;

/// Emoji 彩色字体是否已成功加载。
///
/// GPUI 只把 postscript 名为 `NotoColorEmoji` 的字体当作 emoji 字体，并用
/// `Source::ColorOutline(0)` / `ColorBitmap` 渲染彩色字形；但它的 `load_family`
/// 又会跳过没有拉丁 `m` 字形的字体面。这里在首次打开 Emoji 页时给系统
/// Noto Color Emoji 打一个只改 cmap 的补丁（把 `m` 映射到已有字形），再注入
/// 字体系统，既保留彩色渲染又不触发字体匹配错误。
pub(crate) static COLOR_EMOJI_READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();


pub(crate) fn txt(s: impl Into<String>, size: f32, color: Rgba8) -> Label {
    Label::new(s.into())
        .font_family(ui_font_family())
        .text_size(px(size))
        .text_color(col(color))
}

/// 使用指定字体族创建文本标签。
pub(crate) fn txt_family(s: impl Into<String>, size: f32, color: Rgba8, family: &'static str) -> Label {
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
pub(crate) fn symbol_family(ch: char, available: &std::collections::HashSet<String>) -> Option<&'static str> {
    match flick_builtins::symbol::symbol_fonts::family_for(ch) {
        Some(family) if available.contains(family) => Some(family),
        _ => None,
    }
}

/// 计算一个符号条目应使用的字体族；仅单字符且字体可用时才返回。
///
/// 多字符组合（如键帽序列）直接交给 Emoji 页展示，避免逐字符回退。
pub(crate) fn item_family(item: &str, available: &std::collections::HashSet<String>) -> Option<&'static str> {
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

pub(crate) fn card(p: &Palette) -> Div {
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
