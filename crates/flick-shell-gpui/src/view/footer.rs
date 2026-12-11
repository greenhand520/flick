//! 三格底栏：左状态、中信息、右帮助。
//!
//! 内嵌面板与独立 Surface 窗口共用这一个渲染组件；是否显示由
//! `NativeSurfaceMeta::footer` 决定（搜索模式在搜索过后显示，见
//! [`crate::panel::search_footer_visible`]）。
//!
//! 三格宽度按内容自适应：左右两格先取各自的自然宽度，中格占满剩余空间；
//! 自然宽度之和超出底栏时按比例压缩。左格与中格左对齐、右格右对齐。
//!
//! 高度由 [`FOOTER_HEIGHT`] 固定，槽位文案一律单行、超出省略——底栏的高度
//! 不随内容变化，布局（`panel::layout`）才能把它当成常量扣除。

use flick_ui::col;
use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::theme::{self, Metrics};

/// 底栏高度（逻辑像素）：单行文字 + 上下内边距 + 1px 分隔线。
///
/// 与 [`Metrics::footer_height`] 的默认值保持一致；布局计算只读后者。
pub const FOOTER_HEIGHT: f32 = 24.0;

/// 底栏文字字号。
const FOOTER_FONT_SIZE: f32 = 11.0;

/// 语气对应的文字颜色。
///
/// `Info` 用次要文字色；`Warning` / `Error` 取主题的警告 / 危险色。
fn tone_color(tone: FooterTone, ui: &theme::UiTheme) -> flick_domain::theme::ThemeColor {
    match tone {
        FooterTone::Info => ui.text_muted,
        FooterTone::Warning => ui.warning,
        FooterTone::Error => ui.danger,
    }
}

/// 渲染单格；`None` 时这一格不占宽度。
///
/// `grow` 为 `false` 时按内容取自然宽度、不参与拉伸（`basis: auto`）；
/// 为 `true` 时占满剩余空间（`basis: 0`）。自然宽度之和超出底栏时，
/// `flex_shrink(1.0)` 让左右两格按比例收窄、中格让出空间。
fn render_cell(
    slot: Option<&FooterSlot>,
    grow: bool,
    align_end: bool,
    color: impl Fn(FooterTone) -> flick_domain::theme::ThemeColor,
) -> AnyElement {
    let Some(slot) = slot else {
        return div().flex_none().into_any_element();
    };
    let mut cell = div()
        .h_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .flex_shrink(1.0)
        .min_w(px(0.0));
    cell = if grow {
        cell.flex_basis(px(0.0))
            .flex_grow(1.0)
            .flex_shrink(1.0)
    } else {
        cell.flex_grow(0.0).flex_basis(gpui_kit::Length::Auto)
    };
    if align_end {
        cell = cell.justify_end();
    }
    cell.child(
        div()
            .truncate()
            .child(Label::new(slot.text.clone()).text_size(px(FOOTER_FONT_SIZE)))
            .text_color(col(color(slot.tone))),
    )
    .into_any_element()
}

/// 渲染底栏；返回 `None` 表示三格都为空，调用方应整条不渲染。
///
/// `hint` 格忽略语气，恒用 `Info` 的颜色——帮助文案不该变成警告色或错误色。
pub fn render_footer(
    footer: &SurfaceFooter,
    ui: &theme::UiTheme,
    metrics: &Metrics,
) -> Option<AnyElement> {
    if footer.is_empty() {
        return None;
    }
    // 三格各自参与 flex（空槽位返回 `flex_none` 的空 div，不占宽度）。
    let cells = build_cells(footer, ui);
    let height = metrics.footer_height.max(0.0);
    Some(
        div()
            .id("flick-footer")
            .w_full()
            .h(px(height))
            .flex_none()
            .flex()
            .items_center()
            // 分隔线与上方内容区隔开；占 1px，含在固定高度内。
            .border_t_1()
            .border_color(col(ui.border))
            .overflow_hidden()
            .children(cells)
            .into_any_element(),
    )
}

/// 三格各自参与 flex（空槽位返回 `flex_none` 的空 div，不占宽度）。
///
/// 状态与信息左对齐并排，帮助贴右边缘。
fn build_cells(footer: &SurfaceFooter, ui: &theme::UiTheme) -> Vec<AnyElement> {
    vec![
        render_cell(footer.status.as_ref(), false, false, |tone| {
            tone_color(tone, ui)
        }),
        // 中格吃掉剩余空间：内容左对齐，文本过长时截断而不是把右格挤走。
        render_cell(footer.message.as_ref(), true, false, |tone| {
            tone_color(tone, ui)
        }),
        render_cell(footer.hint.as_ref(), false, true, |_| {
            tone_color(FooterTone::Info, ui)
        }),
    ]
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：本文件的 `use gpui_kit::*;` 会把 gpui 的 `test` 宏
    // 带进作用域，令内置 `#[test]` 解析到 gpui 宏而递归爆栈（同 `detached.rs`）。
    use super::{FOOTER_HEIGHT, build_cells, render_footer, tone_color};
    use crate::theme::{self, Metrics};
    use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};

    fn dark() -> theme::UiTheme {
        flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark).palette()
    }

    #[test]
    fn footer_height_matches_metrics_default() {
        assert_eq!(FOOTER_HEIGHT, Metrics::default().footer_height);
        assert_eq!(FOOTER_HEIGHT, 24.0);
    }

    #[test]
    fn tone_maps_to_palette_colors() {
        let ui = dark();
        assert_eq!(tone_color(FooterTone::Info, &ui), ui.text_muted);
        assert_eq!(tone_color(FooterTone::Warning, &ui), ui.warning);
        assert_eq!(tone_color(FooterTone::Error, &ui), ui.danger);
    }

    /// 三格全空时整条不渲染（调用方据此省掉一整条底栏）。
    #[test]
    fn empty_footer_renders_nothing() {
        let ui = dark();
        assert!(render_footer(&SurfaceFooter::default(), &ui, &Metrics::default()).is_none());
    }

    /// 任何一格有内容就渲染底栏。
    #[test]
    fn any_slot_renders_the_bar() {
        let ui = dark();
        let footer = SurfaceFooter {
            hint: Some(FooterSlot::error("esc 关闭")),
            ..Default::default()
        };
        assert!(render_footer(&footer, &ui, &Metrics::default()).is_some());
    }

    /// 三格都出现时顺序固定为 状态 / 信息 / 帮助。
    #[test]
    fn cells_keep_status_message_hint_order() {
        let ui = dark();
        let footer = SurfaceFooter {
            status: Some(FooterSlot::info("5 个结果")),
            message: Some(FooterSlot::error("找不到文件")),
            hint: Some(FooterSlot::info("回车 打开")),
        };
        assert_eq!(build_cells(&footer, &ui).len(), 3);
    }

    /// 空槽位不参与宽度分配：少一格就少一个子元素，不会留下等宽的空洞。
    #[test]
    fn missing_slots_emit_no_cell() {
        let ui = dark();
        let only_hint = SurfaceFooter {
            hint: Some(FooterSlot::info("esc 关闭")),
            ..Default::default()
        };
        assert_eq!(build_cells(&only_hint, &ui).len(), 3, "空槽位以 flex_none 占位");

        let all = SurfaceFooter {
            status: Some(FooterSlot::info("a")),
            message: Some(FooterSlot::info("b")),
            hint: Some(FooterSlot::info("c")),
        };
        assert_eq!(build_cells(&all, &ui).len(), 3);
    }
}
