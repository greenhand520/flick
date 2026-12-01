//! 主页视图的纯状态与纯计算。
//!
//! 设计文档《主页与统一搜索框设计》§4/§6：面板在「搜索」与「主页」两个视图间
//! 切换，主页六页共用一个与搜索面板等宽的面板；本模块只放可单测的状态与计算，
//! 不引入任何 GPUI 元素（渲染在 `view.rs`）。

use std::time::Instant;

use flick_domain::{HomeSnapshot, HomeTab, PluginSize};

use crate::theme::Metrics;

/// 面板当前视图。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PanelView {
    /// 搜索视图（默认）：搜索框 + 结果列表 / Surface。
    #[default]
    Search,
    /// 主页视图：左侧导航 + 右侧内容，不绘制搜索框。
    Home,
}

/// 主页左侧导航的六个页面。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HomePage {
    /// 概览：最近使用、插件统计、磁盘条形图、备份入口。
    #[default]
    Overview,
    /// 我的插件。
    Plugins,
    /// 快捷方式（全局快捷键）。
    Shortcuts,
    /// 所有功能（全部动作）。
    Actions,
    /// 偏好设置（唯一可写页）。
    Preferences,
    /// 关于。
    About,
}

impl HomePage {
    /// 导航标题。
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Plugins => "我的插件",
            Self::Shortcuts => "快捷方式",
            Self::Actions => "所有功能",
            Self::Preferences => "偏好设置",
            Self::About => "关于",
        }
    }

    /// 导航图标。
    ///
    /// 返回完整图标目录（`gpui_kit::assets::IconName`）而非 `gpui_kit::component`
    /// 的兼容子集：后者只有 106 个变体，缺少 `Puzzle`/`Keyboard`/`ListChecks`。
    pub fn icon(self) -> gpui_kit::assets::IconName {
        use gpui_kit::assets::IconName;
        match self {
            Self::Overview => IconName::LayoutDashboard,
            Self::Plugins => IconName::Puzzle,
            Self::Shortcuts => IconName::Keyboard,
            Self::Actions => IconName::ListChecks,
            Self::Preferences => IconName::Settings,
            Self::About => IconName::Info,
        }
    }

    /// 按导航顺序返回全部页面。
    pub fn all() -> [Self; 6] {
        [
            Self::Overview,
            Self::Plugins,
            Self::Shortcuts,
            Self::Actions,
            Self::Preferences,
            Self::About,
        ]
    }
}

impl From<HomeTab> for HomePage {
    fn from(tab: HomeTab) -> Self {
        match tab {
            HomeTab::Overview => Self::Overview,
            HomeTab::Plugins => Self::Plugins,
            HomeTab::Shortcuts => Self::Shortcuts,
            HomeTab::Actions => Self::Actions,
            HomeTab::Preferences => Self::Preferences,
            HomeTab::About => Self::About,
        }
    }
}

impl From<HomePage> for HomeTab {
    fn from(page: HomePage) -> Self {
        match page {
            HomePage::Overview => Self::Overview,
            HomePage::Plugins => Self::Plugins,
            HomePage::Shortcuts => Self::Shortcuts,
            HomePage::Actions => Self::Actions,
            HomePage::Preferences => Self::Preferences,
            HomePage::About => Self::About,
        }
    }
}

/// 左侧导航宽度。
pub const HOME_NAV_WIDTH: f32 = 160.0;
/// 单个导航项高度。
pub const HOME_NAV_ROW_HEIGHT: f32 = 40.0;
/// 主页最小高度。
pub const HOME_MIN_HEIGHT: f32 = 280.0;
/// 概览页条形图容器高度。
pub const HOME_CHART_HEIGHT: f32 = 240.0;
/// 条形图单行高度。
pub const HOME_BAR_ROW_HEIGHT: f32 = 22.0;
/// 通用列表行高度。
pub const HOME_ROW_HEIGHT: f32 = 40.0;
/// 「所有功能」行高度。
pub const HOME_ACTION_ROW_HEIGHT: f32 = 36.0;
/// 「偏好设置」行高度。
pub const HOME_SETTING_ROW_HEIGHT: f32 = 56.0;
/// 「关于」行高度。
pub const HOME_ABOUT_ROW_HEIGHT: f32 = 28.0;
/// 内容区上下左右内边距。
pub const HOME_PADDING: f32 = 16.0;
/// 设置变更后的重拉节流窗口（毫秒）。
pub const HOME_REFRESH_THROTTLE_MS: u64 = 200;

/// 主页视图状态。
#[derive(Debug, Default)]
pub struct HomeState {
    /// 当前页面。
    pub page: HomePage,
    /// 最近一次成功拉取的快照。
    pub snapshot: Option<HomeSnapshot>,
    /// 最近一次请求序号；响应小于它即视为过期。
    pub request_id: u64,
    /// 快照失败原因。
    pub error: Option<String>,
    /// 一次性提示（如「备份功能即将支持」）。
    pub notice: Option<String>,
    /// 内容区滚动位置。
    pub scroll: f32,
    /// 上次重拉时间，用于设置变更的 200ms 节流。
    pub last_refresh: Option<Instant>,
}

impl HomeState {
    /// 空状态。
    pub fn new() -> Self {
        Self::default()
    }

    /// 递增并返回新的请求序号。
    pub fn next_request_id(&mut self) -> u64 {
        self.request_id = self.request_id.saturating_add(1);
        self.request_id
    }

    /// 距离上次重拉还需要等待多少毫秒；0 表示可以立刻重拉。
    ///
    /// 调用方在返回 0 时应同时把 `last_refresh` 置为 `now`。
    pub fn refresh_delay_ms(&self, now: Instant) -> u64 {
        match self.last_refresh {
            None => 0,
            Some(last) => {
                let elapsed = now.saturating_duration_since(last).as_millis() as u64;
                HOME_REFRESH_THROTTLE_MS.saturating_sub(elapsed)
            }
        }
    }
}

/// 主页整体高度。
///
/// 主页高度固定为面板最大高度，不随左侧导航切换或内容多少变化：导航页之间
/// 来回切换时窗口尺寸保持稳定，内容超出部分交给内容区自己滚动。
///
/// `Metrics` 的字段是公开的，调用方可能传入小于 `HOME_MIN_HEIGHT` 的
/// `panel_max_height`，因此这里取两者的较大值，避免出现高度塌陷。
pub fn home_height(m: &Metrics) -> f32 {
    m.panel_max_height.max(HOME_MIN_HEIGHT)
}

/// 人类可读的体积字符串。
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 相对时间文案（「刚刚」「N 分钟前」「N 小时前」「N 天前」）。
pub fn relative_time(used_at_secs: u64, now_secs: u64) -> String {
    let delta = now_secs.saturating_sub(used_at_secs);
    match delta {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", delta / 60),
        3600..=86_399 => format!("{} 小时前", delta / 3600),
        _ => format!("{} 天前", delta / 86_400),
    }
}

/// 条形图分段：`(颜色下标, 占最大总量的比例)`。
///
/// 下标 0/1/2/3 依次对应 数据/缓存/临时/本体；为 0 的段直接跳过。
pub fn bar_segments(size: &PluginSize, max_total: u64) -> Vec<(usize, f32)> {
    if max_total == 0 {
        return Vec::new();
    }
    let scale = max_total as f32;
    let parts = [size.data, size.cache, size.tmp, size.body];
    parts
        .iter()
        .enumerate()
        .filter(|(_, value)| **value > 0)
        .map(|(index, value)| (index, *value as f32 / scale))
        .collect()
}

/// 概览页统计卡片：`(插件数, 动作数, Surface 数)`。
pub fn overview_counters(snapshot: &HomeSnapshot) -> (usize, usize, usize) {
    let plugins = snapshot.plugins.len();
    let actions = snapshot
        .plugins
        .iter()
        .map(|plugin| plugin.action_count)
        .sum();
    let surfaces = snapshot
        .plugins
        .iter()
        .map(|plugin| plugin.surface_count)
        .sum();
    (plugins, actions, surfaces)
}

/// 当前枚举值在变体列表里的下标；缺失或不匹配时返回 0。
pub fn enum_index(variants: &[String], current: Option<&str>) -> usize {
    current
        .and_then(|value| variants.iter().position(|variant| variant == value))
        .unwrap_or(0)
}

/// secret 设置项的展示文案。
pub fn secret_hint(configured: bool) -> &'static str {
    if configured { "已设置" } else { "未设置" }
}

/// 解析 Json 设置值；失败返回 `None`（调用方只提示，不提交）。
pub fn parse_json_value(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::PluginUsage;

    /// 六页顺序固定，导航栏依赖它。
    #[test]
    fn pages_are_in_navigation_order() {
        assert_eq!(
            HomePage::all(),
            [
                HomePage::Overview,
                HomePage::Plugins,
                HomePage::Shortcuts,
                HomePage::Actions,
                HomePage::Preferences,
                HomePage::About,
            ]
        );
    }

    /// 主页高度固定为面板最大高度，与内容多少无关。
    #[test]
    fn home_height_is_fixed_to_panel_max_height() {
        let metrics = Metrics::default();
        assert_eq!(home_height(&metrics), metrics.panel_max_height);
    }

    /// 高度只跟面板上限走：上限变大时高度跟着变大，不受内容影响。
    #[test]
    fn home_height_follows_panel_max_height() {
        let short = Metrics {
            panel_max_height: 360.0,
            ..Metrics::default()
        };
        let tall = Metrics {
            panel_max_height: 720.0,
            ..Metrics::default()
        };
        assert_eq!(home_height(&short), 360.0);
        assert_eq!(home_height(&tall), 720.0);
    }

    /// 条形图分段跳过 0 值，并按最大总量归一化。
    #[test]
    fn bar_segments_skip_zero_parts_and_normalize() {
        let size = PluginSize {
            data: 50,
            cache: 25,
            tmp: 0,
            body: 25,
        };
        assert_eq!(
            bar_segments(&size, 100),
            vec![(0, 0.5), (1, 0.25), (3, 0.25)]
        );
        assert!(bar_segments(&size, 0).is_empty());
    }

    /// 体积格式：小于 1KB 用字节，其余保留一位小数。
    #[test]
    fn format_size_switches_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }

    /// 相对时间四档。
    #[test]
    fn relative_time_buckets() {
        assert_eq!(relative_time(100, 130), "刚刚");
        assert_eq!(relative_time(100, 220), "2 分钟前");
        assert_eq!(relative_time(100, 100 + 7200), "2 小时前");
        assert_eq!(relative_time(100, 100 + 3 * 86_400), "3 天前");
    }

    /// `request_id` 单调递增，且节流窗口内返回的等待时间为正。
    #[test]
    fn request_ids_are_monotonic_and_throttled() {
        let mut state = HomeState::new();
        let first = state.next_request_id();
        let second = state.next_request_id();
        assert!(second > first);

        let now = Instant::now();
        assert_eq!(state.refresh_delay_ms(now), 0);
        state.last_refresh = Some(now);
        assert_eq!(state.refresh_delay_ms(now), HOME_REFRESH_THROTTLE_MS);
    }

    /// 概览页统计卡片的三个数字来自快照。
    #[test]
    fn overview_counters_sum_snapshot() {
        let snapshot = HomeSnapshot {
            plugins: vec![
                PluginUsage {
                    plugin_id: "a".into(),
                    name: "A".into(),
                    version: "1".into(),
                    author: "x".into(),
                    action_count: 2,
                    surface_count: 1,
                    size: PluginSize::default(),
                },
                PluginUsage {
                    plugin_id: "b".into(),
                    name: "B".into(),
                    version: "1".into(),
                    author: "y".into(),
                    action_count: 3,
                    surface_count: 0,
                    size: PluginSize::default(),
                },
            ],
            ..HomeSnapshot::default()
        };
        assert_eq!(overview_counters(&snapshot), (2, 5, 1));
    }

    /// 空快照的统计全为 0。
    #[test]
    fn overview_counters_handle_empty_snapshot() {
        assert_eq!(overview_counters(&HomeSnapshot::default()), (0, 0, 0));
    }

    /// 枚举控件需要把当前值放到正确下标，值缺失时退回默认值。
    #[test]
    fn enum_index_finds_current_variant() {
        let variants = vec!["dark".to_string(), "light".to_string()];
        assert_eq!(enum_index(&variants, Some("light")), 1);
        assert_eq!(enum_index(&variants, None), 0);
        assert_eq!(enum_index(&variants, Some("missing")), 0);
    }

    /// secret 项的展示文案。
    #[test]
    fn secret_hint_reports_configured_state() {
        assert_eq!(secret_hint(true), "已设置");
        assert_eq!(secret_hint(false), "未设置");
    }

    /// Json 输入校验：能解析才允许提交。
    #[test]
    fn json_value_parses_only_valid_json() {
        assert!(parse_json_value("{\"a\":1}").is_some());
        assert!(parse_json_value("{oops").is_none());
    }

    /// 面板最大高度小于主页下限时仍返回下限，不 panic。
    #[test]
    fn home_height_survives_max_below_min() {
        let metrics = Metrics {
            panel_max_height: 100.0,
            ..Metrics::default()
        };
        assert_eq!(home_height(&metrics), HOME_MIN_HEIGHT);
    }
}
