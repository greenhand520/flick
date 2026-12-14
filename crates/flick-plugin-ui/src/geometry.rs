//! 独立 Surface 的**几何常量**（与摆放无关的那几个数字）。
//!
//! 尺寸与摆放在 [`crate::placement`]；这里只留两边共用的常量，免得
//! `placement` 与调用方各自抄一份宽度、内边距。

/// 独立窗口默认宽度（与内嵌面板一致）。
pub const DETACHED_WIDTH: f32 = crate::metrics::PANEL_WIDTH;

/// 独立窗口左右内边距，同时也是标题栏内容的内边距。
pub const DETACHED_PAD_V: f32 = 16.0;

/// 无搜索框时独立窗口标题栏的高度。
pub const DETACHED_TITLEBAR_HEIGHT: f32 = 44.0;

/// 有搜索框时顶栏的高度（等于宿主搜索行的高度）。
pub const PANEL_INPUT_HEIGHT: f32 = 64.0;

/// 同屏多窗口的级联步长与回绕窗口数。
pub const DETACHED_CASCADE_STEP: f32 = 24.0;

/// 级联偏移的循环周期：第 9 个窗口回到原点。
pub const DETACHED_CASCADE_WRAP: usize = 8;

/// 窗口宽高下界。
pub const DETACHED_MIN_SIDE: f32 = flick_domain::SURFACE_MIN_SIDE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::Metrics;

    /// 默认 `Metrics`：这些期望值钉住的就是宿主默认尺寸。
    fn m() -> Metrics {
        Metrics::default()
    }

    #[test]
    fn embedded_budget_matches_the_embedded_formula() {
        // 600 − 48 − 8 − 12 − 12
        assert_eq!(crate::placement::embedded_content_budget(&m()), 520.0);
    }

    /// 默认尺寸：520 内容区 + 44 顶栏 + 16 下内边距 = 580。
    #[test]
    fn default_size_is_content_budget_plus_chrome() {
        let (w, h) = crate::placement::detached_size(false, None, false, 4096.0, 2160.0);
        assert_eq!((w, h), (DETACHED_WIDTH, 580.0));
    }
}
