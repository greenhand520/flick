//! 面板与独立 Surface 窗口的尺寸口径（逻辑像素，纯数据）。
//!
//! 这些数字决定「弹窗该多大」，与主题解析无关：内嵌面板、独立窗口、daemon 的
//! 窗口预计算都用同一份默认值，所以放在这里而不是 shell 的 `theme.rs` 里。

/// 面板与独立 Surface 窗口共用的逻辑宽度（单一来源）。
///
/// `Metrics::default().width` 与 `detached::DETACHED_WIDTH`
/// 全部派生自这里，避免三处字面量各写一份 800.0 而漂移。
pub const PANEL_WIDTH: f32 = 800.0;

/// 卡片、插件绘制区与搜索框共用的圆角。
pub const CARD_RADIUS: f32 = 13.0;

/// 主页普通按钮（不含开关）的圆角。
pub const BUTTON_RADIUS: f32 = 10.0;

/// 面板尺寸（逻辑像素），来源见设计 §4.1。
///
/// 注意：这里全部是“面板卡片内部”的尺寸；面板距屏幕顶部的位置由
/// `lib.rs::PANEL_TOP_MARGIN` 控制，不在这里。
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    /// 面板总宽度；结果行、输入行都按这个宽度布局。
    pub width: f32,
    /// 搜索输入行的高度（只是这一行的高度，不是距屏幕顶部的距离）。
    /// 空态时整个面板高度就等于它。
    pub input_height: f32,
    /// 单条结果行的高度。
    pub row_height: f32,
    /// 相邻两条结果行之间的垂直间距。
    pub row_gap: f32,
    /// 面板**内容区**的最大高度（输入行 + 间距 + 结果区/Surface 区）。
    ///
    /// 底栏不计在内：搜索模式在搜索落地后、Surface 在插件声明了底栏时，才会在
    /// 内容上限之外再加「间隔 + 底栏」那一块，因此窗口总高最大为
    /// [`Metrics::panel_max_height_with_footer`]。
    pub panel_max_height: f32,
    /// 面板卡片圆角；视觉上取窗口圆角（26）的一半，故为 13。
    pub radius_panel: f32,
    /// 单条结果行的圆角。
    pub radius_row: f32,
    /// 卡片圆角。
    pub radius_card: f32,
    /// 普通按钮圆角。
    pub radius_button: f32,
    /// 搜索输入框圆角。
    pub radius_input: f32,
    /// 结果矩形圆角。
    pub radius_result: f32,
    /// 面板左右内边距；控制内容（包括搜索图标）距离卡片左右边缘的距离。
    /// 放大镜到左边距离 = 此值 + `input_padding_h`（已覆盖 gpui 默认内边距）。
    pub padding_h: f32,
    /// 图标尺寸预留 token；当前查询行图标使用 gpui-kit 默认尺寸，尚未直接使用此值。
    pub icon_size: f32,
    /// 搜索行与下方结果区 / Surface 区之间的垂直间距。
    pub content_gap: f32,
    /// 搜索输入框自身（gpui Input）的左右内边距；用于覆盖 gpui 默认的 Large=12px，
    /// 在不改变字体大小的前提下把放大镜/文字拉近卡片边缘。
    pub input_padding_h: f32,
    /// 内容区与底栏之间的透明间隔（底栏不可见时不存在）。
    ///
    /// 卡片四周的内边距恒为 `padding_h`，底栏压在卡片底沿上，所以它与内容区
    /// 之间的这道留白单独由本值提供——不再叠加在卡片底边内边距之上。
    pub padding_bottom: f32,
    /// 底栏高度（含上方的分隔线与自身内边距；渲染层不再额外加边距）。
    pub footer_height: f32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            width: PANEL_WIDTH,
            input_height: 48.0,
            row_height: 56.0,
            row_gap: 12.0,
            panel_max_height: 600.0,
            // 与搜索框 / 卡片共用同一套 13px 圆角。
            radius_panel: CARD_RADIUS,
            radius_row: 13.0,
            radius_card: CARD_RADIUS,
            radius_button: BUTTON_RADIUS,
            radius_input: CARD_RADIUS,
            radius_result: CARD_RADIUS,
            padding_h: 12.0,
            icon_size: 24.0,
            content_gap: 8.0,
            input_padding_h: 4.0,
            padding_bottom: 12.0,
            footer_height: 30.0,
        }
    }
}

impl Metrics {
    /// 面板内容上限 + 底栏那一块：整个窗口卡片的最大高度。
    ///
    /// `panel_max_height` 本身描述的是「输入行 + 间距 + 结果区」的上限；底栏
    /// 连同它与内容区之间的间隔占的是卡片底部的额外一条，不能挤占结果区，
    /// 所以两者相加。需要这个值时一律调用本方法，不要在别处自己加
    /// `footer_height`。
    pub fn panel_max_height_with_footer(&self) -> f32 {
        self.panel_max_height + self.padding_bottom + self.footer_height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 底栏高度是唯一来源：面板内容上限加上它正好等于「结果区上限 + 底栏」。
    #[test]
    fn footer_height_is_added_to_panel_max_height() {
        let m = Metrics::default();
        assert_eq!(m.footer_height, 30.0);
        assert_eq!(m.panel_max_height, 600.0);
        assert_eq!(m.padding_bottom, 12.0);
        // 600 内容 + 12 间隔 + 30 底栏。
        assert_eq!(m.panel_max_height_with_footer(), 642.0);
    }
}
