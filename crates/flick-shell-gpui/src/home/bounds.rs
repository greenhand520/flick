//! 主页窗口默认尺寸与显示器夹取。

/// 主页窗口默认宽度（逻辑像素）。
pub(crate) const HOME_WINDOW_DEFAULT_WIDTH: f32 = 900.0;
/// 主页窗口默认高度（逻辑像素）。
pub(crate) const HOME_WINDOW_DEFAULT_HEIGHT: f32 = 640.0;
/// 主页窗口最小宽度，避免缩放后内容不可用。
pub(crate) const HOME_WINDOW_MIN_WIDTH: f32 = 640.0;
/// 主页窗口最小高度。
pub(crate) const HOME_WINDOW_MIN_HEIGHT: f32 = 420.0;

/// 计算主页窗口在给定显示器上的边界。
///
/// `display` 是 `(origin_x, origin_y, width, height)`。返回同样的四元组，
/// 宽高优先取默认尺寸，显示器过小时收缩到「显示器尺寸减边距」，并保证不
/// 超过显示器底边。
pub(crate) fn home_window_bounds(display: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let (origin_x, origin_y, display_w, display_h) = display;
    let avail_w = (display_w - 40.0).max(1.0);
    let avail_h = (display_h - 80.0).max(1.0);
    let width = HOME_WINDOW_DEFAULT_WIDTH
        .min(avail_w)
        .max(HOME_WINDOW_MIN_WIDTH.min(avail_w));
    let height = HOME_WINDOW_DEFAULT_HEIGHT
        .min(avail_h)
        .max(HOME_WINDOW_MIN_HEIGHT.min(avail_h));
    let x = origin_x + (display_w - width) / 2.0;
    let y = origin_y + 40.0;
    let max_y = origin_y + display_h - height;
    let y = if max_y < origin_y { origin_y } else { y.min(max_y) };
    (x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_window_bounds_centers_and_clamps_to_display() {
        let (x, y, w, h) = home_window_bounds((0.0, 0.0, 1280.0, 720.0));
        assert_eq!(w, 900.0);
        assert_eq!(h, 640.0);
        assert_eq!(x, 190.0);
        assert_eq!(y, 40.0);
    }

    #[test]
    fn home_window_bounds_shrinks_when_display_is_small() {
        let (x, y, w, h) = home_window_bounds((100.0, 80.0, 700.0, 500.0));
        assert_eq!(w, 660.0);
        assert_eq!(h, 420.0);
        assert_eq!(x, 120.0);
        assert_eq!(y, 120.0);
    }
}
