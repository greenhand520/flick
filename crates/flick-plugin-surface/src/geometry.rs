//! 独立 Surface 窗口的尺寸与摆放口径（纯算术，可脱离 gpui 单测）。
//!
//! 内嵌面板（`flick-shell-gpui::panel::layout`）与独立窗口必须用同一套数字，
//! 否则同一个 Surface 换壳后会莫名变矮——这正是把这段算术从 shell 里搬出来的原因。
//!
//! 口径有三条，改动前务必一起读：
//! 1. 插件声明的尺寸**只描述内容区**，窗口开销（顶栏、下内边距、底栏）由宿主另加。
//! 2. 两种形态**不保证等高**：内嵌受「屏高 − 顶部留白 − 安全区」约束，独立窗口是
//!    顶层窗口、不必给搜索面板让位，只把上限压到内嵌的默认内容预算。
//! 3. 底栏块 = `padding_bottom`（与内容区的透明间隔）+ `footer_height`，它属于窗口
//!    开销，不占内容预算。

use flick_domain::SurfacePosition;

/// 独立窗口默认宽度（与内嵌面板一致）。
pub const DETACHED_WIDTH: f32 = 800.0;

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

/// 计算窗口开销所需的一小组主题数字。
///
/// 由调用方从主题（内嵌用 `Metrics`、独立窗口用默认 `Metrics`）填好传入：
/// 本模块不持有主题数字，避免两处各写一份常量。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeMetrics {
    /// 内嵌面板的高度上限。
    pub panel_max_height: f32,
    /// 搜索行高度。
    pub input_height: f32,
    /// 内容区与结果区/底栏之间的间距。
    pub content_gap: f32,
    /// 面板底部的内边距；也是内容区与底栏之间的透明间隔。
    pub padding_bottom: f32,
    /// 面板水平内边距。
    pub padding_h: f32,
    /// 底栏高度。
    pub footer_height: f32,
}

/// 内嵌面板里 Surface 内容区的默认高度。
///
/// 独立窗口的**默认**高度也以它为准，所以屏幕够高时没声明尺寸的 Surface 换壳后
/// 看起来一样高（只多一条顶栏）。
pub fn embedded_content_budget(m: &ChromeMetrics) -> f32 {
    (m.panel_max_height - m.input_height - m.content_gap - m.padding_bottom - m.padding_h).max(0.0)
}

/// 独立窗口顶栏高度：有搜索框时就是搜索行，否则是标题栏。
pub fn title_bar_height(needs_search: bool) -> f32 {
    if needs_search {
        PANEL_INPUT_HEIGHT
    } else {
        DETACHED_TITLEBAR_HEIGHT
    }
}

/// 底栏连同其上方间隔占的高度；`footer` 为 false 时为 0。
pub fn footer_reserve_height(m: &ChromeMetrics, footer: bool) -> f32 {
    if footer {
        m.padding_bottom + m.footer_height
    } else {
        0.0
    }
}

/// 独立窗口里「内容区之外」的高度：顶栏 + 下内边距 + 底栏块。
pub fn detached_chrome_height(m: &ChromeMetrics, needs_search: bool, footer: bool) -> f32 {
    title_bar_height(needs_search) + DETACHED_PAD_V + footer_reserve_height(m, footer)
}

/// 由是否有搜索框与插件声明的几何计算独立窗口尺寸 `(宽, 高)`。
///
/// 上界由目标显示器尺寸决定（`screen_w` / `screen_h`），下界统一为
/// [`DETACHED_MIN_SIDE`]——插件给出负数或极小值也不会退化成不可用窗口。
pub fn detached_size(
    m: &ChromeMetrics,
    needs_search: bool,
    geometry: Option<SurfacePosition>,
    footer: bool,
    screen_w: f32,
    screen_h: f32,
) -> (f32, f32) {
    let footer_h = footer_reserve_height(m, footer);
    let chrome = detached_chrome_height(m, needs_search, footer);
    let content_budget = embedded_content_budget(m);
    let default_h = chrome + content_budget;

    // 上界不能低于下界，否则 `clamp` 会 panic。
    let max_w = screen_w.max(DETACHED_MIN_SIDE);
    let max_h = screen_h.max(DETACHED_MIN_SIDE);
    // 顶层窗口不必给下方的搜索面板让位，上限取整屏减窗口开销；再与内嵌的内容
    // 预算取小，独立窗口不会比内嵌的默认内容区更高。
    let content_cap = (max_h - (chrome - footer_h)).max(0.0).min(content_budget);
    // 声明尺寸描述内容区，所以先夹内容区再加窗口开销——直接夹整窗会把
    // 顶栏与内边距从插件要的内容区里扣掉。
    let (w, h) = match geometry.and_then(SurfacePosition::size) {
        Some(size) => (size.width, chrome + size.height.max(0.0).min(content_cap)),
        None => (DETACHED_WIDTH, default_h.min(chrome + content_cap)),
    };
    (
        w.clamp(DETACHED_MIN_SIDE, max_w),
        h.clamp(DETACHED_MIN_SIDE, max_h),
    )
}

/// 计算独立窗口在目标显示器内的最终 bounds `(x, y, w, h)`。
///
/// `display` 是**已解析好的目标显示器**矩形。选屏由调用方按
/// [`SurfacePosition`] 的显示器原点决定。
///
/// 位置规则：
/// - [`SurfacePosition::Cursor`]：声明的**内容区**左上角贴住 `cursor`（再叠加
///   声明的偏移），窗口顶边因此要上移顶栏那一段；拿不到光标时退回该屏居中。
/// - 其余模式：居中于 `display`，再叠加 [`cascade_offset`] 错开同屏多窗口。
///
/// Wayland 客户端无法直接指定窗口坐标，插件想挪动窗口只能靠「选哪块屏 + 屏内
/// 偏移」表达；无论哪种模式，最终都逐轴夹进显示器，保证窗口完整可见。
pub fn detached_bounds(
    m: &ChromeMetrics,
    display: (f32, f32, f32, f32),
    cursor: Option<(f32, f32)>,
    index: usize,
    needs_search: bool,
    geometry: Option<SurfacePosition>,
    footer: bool,
) -> (f32, f32, f32, f32) {
    let (ox, oy, screen_w, screen_h) = display;
    let (w, h) = detached_size(m, needs_search, geometry, footer, screen_w, screen_h);

    let (dx, dy) = geometry
        .and_then(SurfacePosition::cursor_offset)
        .unwrap_or((0.0, 0.0));

    let at_cursor = matches!(geometry, Some(SurfacePosition::Cursor(..)));
    // 光标定位对齐的是内容区（块首的左上角），窗口顶边只在上方多一截顶栏
    // （上内边距为 0）——底栏挂在内容区下面，不参与上移。
    let above = title_bar_height(needs_search);
    let (base_x, base_y) = match (at_cursor, cursor) {
        (true, Some((cx, cy))) => (cx + dx, cy + dy - above),
        _ => {
            let (cx, cy) = cascade_offset(index);
            (
                ox + (screen_w - w) / 2.0 + dx + cx,
                oy + (screen_h - h) / 2.0 + dy + cy,
            )
        }
    };

    // 夹取到 `[lo, hi]`；若可用区间为负（显示器比窗口还小），退化为贴住 lo。
    let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.max(lo).min(hi) };
    (
        clamp(base_x, ox, ox + screen_w - w),
        clamp(base_y, oy, oy + screen_h - h),
        w,
        h,
    )
}

/// 第 `index` 个独立窗口相对基准位置的级联偏移。
pub fn cascade_offset(index: usize) -> (f32, f32) {
    let n = (index % DETACHED_CASCADE_WRAP) as f32 * DETACHED_CASCADE_STEP;
    (n, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与 shell 的默认 `Metrics` 同值；变了要两边一起改。
    fn m() -> ChromeMetrics {
        ChromeMetrics {
            panel_max_height: 600.0,
            input_height: 48.0,
            content_gap: 8.0,
            padding_bottom: 12.0,
            padding_h: 12.0,
            footer_height: 30.0,
        }
    }

    #[test]
    fn embedded_budget_matches_the_embedded_formula() {
        // 600 − 48 − 8 − 12 − 12
        assert_eq!(embedded_content_budget(&m()), 520.0);
    }

    #[test]
    fn undeclared_surface_gets_budget_plus_chrome() {
        // 520 + (44 + 16)
        let (_, h) = detached_size(&m(), false, None, false, 1920.0, 1080.0);
        assert_eq!(h, 580.0);
    }

    #[test]
    fn declared_size_describes_content_not_window() {
        let geometry = Some(SurfacePosition::sized(300.0, 300.0));
        let (_, h) = detached_size(&m(), false, geometry, false, 1920.0, 1080.0);
        // 300 + 60
        assert_eq!(h, 360.0);
    }

    #[test]
    fn footer_reserve_lands_between_content_and_padding() {
        // 底栏块 = 12 + 30 = 42；顶栏 64 + 下内边距 16 + 42 = 122
        let geometry = Some(SurfacePosition::sized(300.0, 300.0));
        let chrome = detached_chrome_height(&m(), true, true);
        assert_eq!(chrome, 122.0);
        let (_, h) = detached_size(&m(), true, geometry, true, 1920.0, 1080.0);
        assert_eq!(h, 422.0);
    }

    #[test]
    fn screen_smaller_than_min_side_degrades_without_panicking() {
        let geometry = Some(SurfacePosition::sized(5000.0, 5000.0));
        let (w, h) = detached_size(&m(), true, geometry, true, 100.0, 100.0);
        assert!(w >= DETACHED_MIN_SIDE && h >= DETACHED_MIN_SIDE);
    }

    #[test]
    fn cursor_bounds_put_the_content_corner_on_the_cursor() {
        let (x, y, _, _) = detached_bounds(
            &m(),
            (0.0, 0.0, 1920.0, 1080.0),
            Some((500.0, 400.0)),
            0,
            false,
            Some(SurfacePosition::Cursor(None, None)),
            false,
        );
        // 光标对准的是内容区左上角，窗口顶边要上移一个标题栏高（44）。
        assert_eq!((x, y), (500.0, 356.0));
    }
}
