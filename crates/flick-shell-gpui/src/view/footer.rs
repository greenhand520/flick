//! 三格底栏：左 1/4 状态、中 1/2 信息、右 1/4 帮助。
//!
//! 内嵌面板与独立 Surface 窗口共用这一个渲染组件；是否显示由
//! `NativeSurfaceMeta::footer` 决定（搜索模式恒显示）。
//!
//! 高度由 [`FOOTER_HEIGHT`] 固定，槽位文案一律单行、超出省略——底栏的尺寸
//! 不随内容变化，布局（`panel::layout`）才能把它的高度当成常量扣除。

use flick_ui::col;
use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::theme::{self, Metrics};

/// 底栏高度（逻辑像素）：单行文字 + 上下内边距 + 1px 分隔线。
///
/// 与 [`Metrics::footer_height`] 的默认值保持一致；布局计算只读后者。
pub const FOOTER_HEIGHT: f32 = 28.0;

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

/// 渲染单格；`None` 时留空（不渲染占位）。
///
/// `flex` 是这一格的伸缩权重，三格合计 1:2:1；`align_end` 让右格贴右边缘。
fn render_cell(
    slot: Option<&FooterSlot>,
    flex: f32,
    align_end: bool,
    color: impl Fn(FooterTone) -> flick_domain::theme::ThemeColor,
) -> AnyElement {
    let mut cell = div()
        .flex_basis(px(0.0))
        .flex_grow(flex)
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .h_full()
        .flex()
        .items_center()
        .overflow_hidden();
    if align_end {
        cell = cell.justify_end();
    }
    if let Some(slot) = slot {
        cell = cell.child(
            div()
                .truncate()
                .child(Label::new(slot.text.clone()).text_size(px(FOOTER_FONT_SIZE)))
                .text_color(col(color(slot.tone))),
        );
    }
    cell.into_any_element()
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
            .child(render_cell(
                footer.status.as_ref(),
                1.0,
                false,
                |tone| tone_color(tone, ui),
            ))
            .child(render_cell(
                footer.message.as_ref(),
                2.0,
                false,
                |tone| tone_color(tone, ui),
            ))
            .child(render_cell(footer.hint.as_ref(), 1.0, true, |_| {
                tone_color(FooterTone::Info, ui)
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：本文件的 `use gpui_kit::*;` 会把 gpui 的 `test` 宏
    // 带进作用域，令内置 `#[test]` 解析到 gpui 宏而递归爆栈（同 `detached.rs`）。
    use super::{FOOTER_HEIGHT, render_footer, tone_color};
    use crate::theme::{self, Metrics};
    use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};

    fn dark() -> theme::UiTheme {
        flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark).palette()
    }

    #[test]
    fn footer_height_matches_metrics_default() {
        assert_eq!(FOOTER_HEIGHT, Metrics::default().footer_height);
    }

    #[test]
    fn tone_maps_to_palette_colors() {
        let ui = dark();
        assert_eq!(tone_color(FooterTone::Info, &ui), ui.text_muted);
        assert_eq!(tone_color(FooterTone::Warning, &ui), ui.warning);
        assert_eq!(tone_color(FooterTone::Error, &ui), ui.danger);
    }

    /// 三格全空时整条不渲染（调用方据此省掉 28px）。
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
}
