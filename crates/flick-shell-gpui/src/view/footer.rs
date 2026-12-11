//! 三格底栏：左状态、中信息、右帮助。
//!
//! 内嵌面板与独立 Surface 窗口共用这一个渲染组件；是否显示由
//! `NativeSurfaceMeta::footer` 决定（搜索模式在搜索过后显示，见
//! [`crate::panel::search_footer_visible`]）。
//!
//! 三格宽度按内容自适应：左右两格先取各自的自然宽度，中格占满剩余空间；
//! 自然宽度之和超出底栏时按比例压缩。左格与中格左对齐、右格右对齐。
//!
//! 高度由 `Metrics::footer_height` 固定，槽位文案一律单行、超出省略——底栏的
//! 高度不随内容变化，布局（`panel::layout`）才能把它当成常量扣除。

use flick_ui::col;
use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::theme::{self, Metrics};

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

/// 单格在 flex 里的骨架：`(basis, grow, shrink, min_w)`。
///
/// `grow` 为 `None`（空槽位）时整格不渲染；`false` 按内容取自然宽度、
/// 不参与拉伸（`basis: auto`）；`true` 占满剩余空间（`basis: 0`）。
///
/// 自然宽度之和超出底栏时 `shrink` 生效：左右两格按 basis 比例收窄，中格
/// basis 为 0，收缩量也是 0，只在内容超出自身宽度时被截断。
#[derive(Debug, Clone, Copy, PartialEq)]
struct CellLayout {
    basis: Length,
    grow: f32,
    shrink: f32,
    min_width: f32,
}

fn cell_layout(grow: Option<bool>) -> Option<CellLayout> {
    let grow = grow?;
    Some(if grow {
        CellLayout {
            basis: px(0.0).into(),
            grow: 1.0,
            shrink: 1.0,
            min_width: 0.0,
        }
    } else {
        CellLayout {
            basis: Length::Auto,
            grow: 0.0,
            shrink: 1.0,
            min_width: 0.0,
        }
    })
}

/// 渲染单格；空槽位返回 `None`，这一格不占宽度。
fn render_cell(
    slot: Option<&FooterSlot>,
    layout: CellLayout,
    align_end: bool,
    color: impl Fn(FooterTone) -> flick_domain::theme::ThemeColor,
) -> Option<AnyElement> {
    let slot = slot?;
    let mut cell = div()
        .h_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .flex_basis(layout.basis)
        .flex_grow(layout.grow)
        .flex_shrink(layout.shrink)
        .min_w(px(layout.min_width));
    if align_end {
        cell = cell.justify_end();
    }
    Some(
        cell.child(
            div()
                .truncate()
                .child(Label::new(slot.text.clone()).text_size(px(FOOTER_FONT_SIZE)))
                .text_color(col(color(slot.tone))),
        )
        .into_any_element(),
    )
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
    // 三格各自参与 flex（空槽位不出现在子元素里，自然不占宽度）。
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

/// 三格按「状态 / 信息 / 帮助」的顺序固定排列，空槽位整格不出现。
///
/// 前两格按内容取自然宽度并靠左（信息格吃掉剩余空间），帮助格贴右边缘。
fn build_cells(footer: &SurfaceFooter, ui: &theme::UiTheme) -> Vec<AnyElement> {
    let cells = [
        (footer.status.as_ref(), false, false),
        // 中格吃掉剩余空间：内容左对齐，文本过长时截断而不是把右格挤走。
        (footer.message.as_ref(), true, false),
        (footer.hint.as_ref(), false, true),
    ];
    cells
        .into_iter()
        .filter_map(|(slot, grow, align_end)| {
            let layout = cell_layout(Some(grow))?;
            let color = |tone: FooterTone| {
                if align_end {
                    // 帮助文案不该变成警告/错误色。
                    tone_color(FooterTone::Info, ui)
                } else {
                    tone_color(tone, ui)
                }
            };
            render_cell(slot, layout, align_end, color)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：本文件的 `use gpui_kit::*;` 会把 gpui 的 `test` 宏
    // 带进作用域，令内置 `#[test]` 解析到 gpui 宏而递归爆栈（同 `detached.rs`）。
    use super::{Length, build_cells, cell_layout, px, render_footer, tone_color};
    use crate::theme::{self, Metrics};
    use flick_ui::footer::{FooterSlot, FooterTone, SurfaceFooter};

    fn dark() -> theme::UiTheme {
        flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark).palette()
    }

    #[test]
    fn footer_height_is_twenty_four() {
        assert_eq!(Metrics::default().footer_height, 24.0);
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
        assert_eq!(build_cells(&footer, &ui).len(), 3, "三格齐全时才正好三个子元素");
    }

    /// 空槽位不参与宽度分配：整格不出现在子元素里，不会留下等宽的空洞。
    ///
    /// 这是布局侧「(状态非空 or 信息非空) 才预留底栏高度」成立的前提——
    /// 只在 `hint` 里写了帮助的 Surface 不该让内容区矮掉一条底栏。
    #[test]
    fn missing_slots_emit_no_cell() {
        let ui = dark();
        let only_hint = SurfaceFooter {
            hint: Some(FooterSlot::info("esc 关闭")),
            ..Default::default()
        };
        assert_eq!(build_cells(&only_hint, &ui).len(), 1, "只有帮助格");

        let no_hint = SurfaceFooter {
            status: Some(FooterSlot::info("5 个结果")),
            ..Default::default()
        };
        assert_eq!(build_cells(&no_hint, &ui).len(), 1, "只有状态格");

        let empty = SurfaceFooter::default();
        assert!(build_cells(&empty, &ui).is_empty(), "三格全空时没有子元素");
    }

    /// 空槽位没有骨架，有内容才有。
    #[test]
    fn empty_slot_has_no_cell_layout() {
        assert!(cell_layout(None).is_none());
        assert!(cell_layout(Some(true)).is_some());
        assert!(cell_layout(Some(false)).is_some());
    }

    /// 左右两格取自然宽度、不吃剩余空间；中格 basis 归零、吃掉剩余空间。
    ///
    /// 三格宽度 `1:2:1` 的旧写法会强行三等分，正是用户要求「动态调整宽度」
    /// 要换掉的行为，所以这里把 flex 取值钉死。
    #[test]
    fn side_cells_take_natural_width_and_middle_grows() {
        let side = cell_layout(Some(false)).expect("自然宽度格");
        assert_eq!(side.basis, Length::Auto, "左右格按内容取宽");
        assert_eq!(side.grow, 0.0, "左右格不参与拉伸");
        assert_eq!(side.shrink, 1.0, "内容超宽时左右格可收窄");
        assert_eq!(side.min_width, 0.0, "收窄不被最小宽度挡住");

        let middle = cell_layout(Some(true)).expect("中格");
        assert_eq!(middle.basis, Length::from(px(0.0)), "中格不带固有宽度");
        assert_eq!(middle.grow, 1.0, "中格吃掉剩余空间");
        assert_eq!(middle.shrink, 1.0);
    }
}
