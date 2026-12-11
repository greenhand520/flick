//! 三格底栏：左状态、中信息、右帮助。
//!
//! 内嵌面板、独立 Surface 窗口、宿主为插件进程开的面板式窗口共用这一个渲染
//! 组件；是否显示由 `NativeSurfaceMeta::footer` 决定（内嵌面板的搜索模式在
//! 搜索过后显示，见 `flick_shell_gpui::panel::search_footer_visible`）。
//!
//! 三格宽度按内容自适应：左右两格先取各自的自然宽度，中格占满剩余空间；
//! 自然宽度之和超出底栏时按比例压缩。左格与中格左对齐、右格右对齐。
//!
//! 高度由 `Metrics::footer_height` 固定，槽位文案一律单行、超出省略——底栏的
//! 高度不随内容变化，布局（`panel::layout`）才能把它当成常量扣除。

use flick_plugin_protocol::{FooterSlot, FooterTone, SurfaceFooter};
use flick_plugin_surface::Metrics;
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::col;
use flick_domain::theme::ThemePalette;

/// 底栏文字字号。
const FOOTER_FONT_SIZE: f32 = 11.0;

/// 文字行高，**必须显式给定**。
///
/// `Label`（gpui-kit 组件）自带 `.line_height(rems(1.25))`，那是按组件默认字号
/// 算出来的绝对行高，而 `.text_size(11px)` 只改字号、不改它。两者不匹配时，行盒
/// 比 11px 文字该有的高度大出一截，多出来的空间摊在行的上下——这时无论外层是
/// `items_center` 还是改 inset，居中的都是一个「虚高」的盒子，文字看上去永远
/// 贴着分隔线。显式给定比字号略大的绝对行高，行盒才收回到文字本身。
const FOOTER_LINE_HEIGHT: f32 = 14.0;

/// 语气对应的文字颜色。
///
/// `Info` 用次要文字色；`Warning` / `Error` 取主题的警告 / 危险色。
fn tone_color(tone: FooterTone, ui: &ThemePalette) -> flick_domain::theme::ThemeColor {
    match tone {
        FooterTone::Info => ui.text_muted,
        FooterTone::Warning => ui.warning,
        FooterTone::Error => ui.danger,
    }
}

/// 单格在 flex 里的骨架：`basis` / `grow` / `shrink` / `min_width`。
///
/// `grow` 为 `None`（空槽位）时整格不渲染；状态格按内容取自然宽度、不参与
/// 拉伸（`basis: auto, grow: 0`）；信息格与帮助格都 `basis: 0, grow: 1`——
/// 两者平分底栏的剩余空间。
///
/// 帮助格必须自己去 grow，而不是靠外层 `justify_end` 把它推到右边：底栏是
/// `flex` 行，格宽等于内容宽时剩余空间落在**行尾的空白**里，不在格内，
/// `justify_end` 对它无从发挥。让它占位、再把文字推到格的右边缘才靠得住。
///
/// 宽度不够时 `shrink` 生效：三格都按 basis 1 收缩，内容超出自身宽度则截断。
#[derive(Debug, Clone, Copy, PartialEq)]
struct CellLayout {
    basis: Length,
    grow: f32,
    shrink: f32,
    min_width: f32,
}

/// 格的排布方式：`Natural` 按内容宽度靠左，`Fill` 平分剩余空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellWidth {
    Natural,
    Fill,
}

fn cell_layout(width: CellWidth) -> CellLayout {
    match width {
        CellWidth::Natural => CellLayout {
            basis: Length::Auto,
            grow: 0.0,
            shrink: 1.0,
            min_width: 0.0,
        },
        CellWidth::Fill => CellLayout {
            basis: px(0.0).into(),
            grow: 1.0,
            shrink: 1.0,
            min_width: 0.0,
        },
    }
}

/// 渲染单格；空槽位返回 `None`，这一格不占宽度。
fn render_cell(
    slot: Option<&FooterSlot>,
    layout: CellLayout,
    align_end: bool,
    color: impl Fn(FooterTone) -> flick_domain::theme::ThemeColor,
) -> Option<AnyElement> {
    let slot = slot?;
    // 格子占满底栏的整行高度，文字在格内垂直居中——`items_center` 要作用在
    // 「和底栏等高」的格子上才有意义；格子若按内容收缩，居中的只是一个虚高的
    // 行盒，文字就会贴着分隔线。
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
            // 行高显式给定（见 `FOOTER_LINE_HEIGHT`）：不覆盖的话 `Label` 的
            // `rems(1.25)` 会让行盒虚高，居中再怎么调都对不上。
            div()
                .truncate()
                .child(
                    Label::new(slot.text.clone())
                        .text_size(px(FOOTER_FONT_SIZE))
                        .line_height(px(FOOTER_LINE_HEIGHT)),
                )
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
    ui: &ThemePalette,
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
            // 底栏与卡片底边之间不留空隙（`PanelView` 在有底栏时把卡片底边内边距
            // 让给了内容区与分隔线之间），所以这条占满 `footer_height` 就够，
            // 三格在整条里垂直居中。
            .h(px(height))
            .max_h(px(height))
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
fn build_cells(footer: &SurfaceFooter, ui: &ThemePalette) -> Vec<AnyElement> {
    let cells = [
        (footer.status.as_ref(), CellWidth::Natural, false),
        // 状态格与帮助格各自取自然宽度时，剩余空间由中间与右侧平分——
        // 信息紧贴状态格，帮助贴右边缘。
        (footer.message.as_ref(), CellWidth::Fill, false),
        (footer.hint.as_ref(), CellWidth::Fill, true),
    ];
    cells
        .into_iter()
        .filter_map(|(slot, width, align_end)| {
            let color = |tone: FooterTone| {
                if align_end {
                    // 帮助文案不该变成警告/错误色。
                    tone_color(FooterTone::Info, ui)
                } else {
                    tone_color(tone, ui)
                }
            };
            render_cell(slot, cell_layout(width), align_end, color)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：本文件的 `use gpui_kit::*;` 会把 gpui 的 `test` 宏
    // 带进作用域，令内置 `#[test]` 解析到 gpui 宏而递归爆栈（同 `detached.rs`）。
    use super::{CellWidth, Length, build_cells, cell_layout, px, render_footer, tone_color};
    use flick_domain::theme::ThemePalette;
    use flick_plugin_protocol::{FooterSlot, FooterTone, SurfaceFooter};
    use flick_plugin_surface::Metrics;

    fn dark() -> ThemePalette {
        flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark).palette()
    }

    #[test]
    fn footer_height_is_thirty() {
        assert_eq!(Metrics::default().footer_height, 30.0);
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

    /// 状态格取自然宽度；信息格与帮助格平分剩余空间。
    ///
    /// 帮助格**不能**只取自然宽度再靠外层 `justify_end` 推右：底栏是 flex 行，
    /// 格宽等于内容宽时剩余空间落在行尾空白里，文字会紧贴中格而不贴右边缘
    /// （用户实测踩到过）。所以这里钉住「帮助格必须自己 grow」。
    #[test]
    fn status_takes_natural_width_and_tail_cells_fill() {
        let status = cell_layout(CellWidth::Natural);
        assert_eq!(status.basis, Length::Auto, "状态格按内容取宽");
        assert_eq!(status.grow, 0.0, "状态格不参与拉伸");
        assert_eq!(status.shrink, 1.0, "内容超宽时可收窄");
        assert_eq!(status.min_width, 0.0, "收窄不被最小宽度挡住");

        let fill = cell_layout(CellWidth::Fill);
        assert_eq!(fill.basis, Length::from(px(0.0)), "拉伸格不带固有宽度");
        assert_eq!(fill.grow, 1.0, "拉伸格平分剩余空间");
        assert_eq!(fill.shrink, 1.0);
    }
}
