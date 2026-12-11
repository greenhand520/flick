//! 跨文件共享的渲染原料：调色板、文本/卡片/图标、主题同步、关键词校验。
//!
//! 这里全部是自由函数与类型别名，不持有任何视图状态。

use std::sync::Arc;

use flick_domain::IconRef;
use flick_plugin_ui_gpui::col;
use gpui_kit::component::label::Label;
use gpui_kit::*;

/// 由 RGBA 四元组构成的颜色别名。
pub(super) type Rgba8 = (u8, u8, u8, u8);

/// 下拉菜单项的回调：`cx.listener` 造出来的闭包，签名固定。
///
/// 菜单构建闭包是 `Fn`（每次展开都会重新调用），回调必须可复制，
/// 所以统一用 [`std::rc::Rc`] 包一层。
pub(super) type MenuHandler = dyn Fn(&ClickEvent, &mut Window, &mut App);

/// 一个下拉菜单项：标题 + 回调。
pub(super) type MenuEntry = (String, std::rc::Rc<MenuHandler>);

/// 管理界面的分页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    /// 搜索引擎。
    Engines,
    /// 收藏的网站（按分类分组）。
    Sites,
    /// 分类管理。
    Categories,
}

impl Tab {
    /// 分页胶囊上的文字。
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Engines => "搜索引擎",
            Self::Sites => "网站",
            Self::Categories => "分类",
        }
    }

    /// 全部分页，按展示顺序。
    pub(super) const ALL: [Self; 3] = [Self::Engines, Self::Sites, Self::Categories];
}

/// 语义配色面板（与 Emoji 插件保持一致）。
#[derive(Clone, Copy)]
pub(super) struct Palette {
    /// 页面背景。
    pub(super) bg: Rgba8,
    /// 卡片背景。
    pub(super) card: Rgba8,
    /// 主文本色。
    pub(super) text: Rgba8,
    /// 次要文本色。
    pub(super) muted: Rgba8,
    /// 边框色。
    pub(super) border: Rgba8,
    /// 强调色。
    pub(super) accent: Rgba8,
}

impl Palette {
    /// 从宿主主题快照生成语义色板。
    pub(super) fn from_snapshot(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            bg: color(palette.panel_bg),
            card: color(palette.surface),
            text: color(palette.text),
            muted: color(palette.text_muted),
            border: color(palette.border),
            accent: color(palette.accent),
        }
    }
}

/// 探测系统实际安装的 UI 无衬线字体族（Linux 上没有 `.SystemUIFont` 别名）。
pub(super) fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", "sans-serif"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                text.split(',')
                    .next()
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| "Noto Sans CJK SC".to_string())
    })
}

/// 创建文本标签。
pub(super) fn txt(s: impl Into<String>, size: f32, color: Rgba8) -> Label {
    Label::new(s.into())
        .font_family(ui_font_family())
        .text_size(px(size))
        .text_color(col(color))
}

/// 标准卡片容器。
pub(super) fn card(p: &Palette) -> Div {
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

/// 把 RGBA 四元组转成 gpui-kit 的 Hsla（供 gpui-component 组件用）。
pub(super) fn rgba_to_hsla(color: Rgba8) -> gpui_kit::Hsla {
    gpui_kit::Rgba {
        r: color.0 as f32 / 255.0,
        g: color.1 as f32 / 255.0,
        b: color.2 as f32 / 255.0,
        a: color.3 as f32 / 255.0,
    }
    .into()
}

/// 把宿主主题快照同步到 gpui-component 的全局 Theme。
///
/// 独立 Surface 窗口不在面板窗口里，`ThemeChanged` 广播时宿主只刷新了
/// 它自己的全局 Theme；gpui-component 组件（输入框、按钮、开关、下拉）
/// 的颜色从这份全局 Theme 读取，插件视图在 `apply_theme_snapshot`
/// 回调里再同步一次，组件颜色才能跟着主题切换。
pub(super) fn sync_component_theme(snapshot: &flick_domain::theme::ThemeSnapshot, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode as KitMode};

    let palette = snapshot.palette();
    let mode = match snapshot.mode {
        flick_domain::ThemeMode::Dark => KitMode::Dark,
        flick_domain::ThemeMode::Light => KitMode::Light,
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        let color = |value: flick_domain::theme::ThemeColor| {
            rgba_to_hsla((value.r, value.g, value.b, value.a))
        };
        theme.colors.popover = color(palette.panel_bg);
        theme.colors.popover_foreground = color(palette.text);
        theme.colors.accent = color(palette.accent);
        theme.colors.accent_foreground = color(palette.accent_fg);
        // 暗色模式下开关内部圆圈用白色（用户要求），亮色模式回到组件默认。
        // `Theme::update` 结束时 reconcile 会把这个 colors 编辑同步到
        // tokens.switch_thumb（Switch 的 thumb 色只读 tokens）。
        if snapshot.mode == flick_domain::ThemeMode::Dark {
            theme.colors.switch_thumb = rgba_to_hsla((255, 255, 255, 255));
        }
        theme.radius = gpui_kit::px(snapshot.pack.radii.button);
        theme.font_family = ui_font_family().into();
    });
}

/// 图标展示尺寸（逻辑像素）。
pub(super) const ICON_SIZE: f32 = 22.0;

/// 字段标签（「名称」「关键词」「首页」等输入框旁的小字）字号。
///
/// 统一常量便于调档；当前 13px（用户要求在 11px 基础上增大 2 号）。
pub(super) const LABEL_SIZE: f32 = 13.0;

/// 渲染一个图标：内联 SVG 或位图文件。
pub(super) fn icon_view(icon: &IconRef, size: f32) -> AnyElement {
    match icon {
        IconRef::Svg(text) => {
            let bytes = text.as_bytes().to_vec();
            img(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
                .w(px(size))
                .h(px(size))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        }
        IconRef::Path(path) => {
            if is_raster(path) {
                img(std::path::PathBuf::from(path))
                    .w(px(size))
                    .h(px(size))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else if let Ok(bytes) = std::fs::read(path) {
                img(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
                    .w(px(size))
                    .h(px(size))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div().w(px(size)).h(px(size)).into_any_element()
            }
        }
    }
}

/// 按扩展名判断是否位图文件。
pub(super) fn is_raster(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        "png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "tif", "tiff",
    ]
    .iter()
    .any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// 生成新条目的 id：`<kind>-<时间戳后缀>`，避免引入额外依赖。
pub(super) fn new_id(kind: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{kind}-{}", nanos % 1_000_000_000)
}

/// 解析关键词输入：按空白切分并校验每个词。
///
/// 关键词用于触发匹配，不能包含符号或空格（词内出现符号直接拒绝，
/// 让提示区告知用户），返回 `Err` 说明原因。
pub(super) fn parse_keywords(text: &str) -> Result<Vec<String>, String> {
    let keywords: Vec<String> = text
        .split_whitespace()
        .map(|word| word.to_string())
        .collect();
    if keywords.is_empty() {
        return Err("至少保留一个关键词".into());
    }
    for word in &keywords {
        if !word.chars().all(|ch| ch.is_alphanumeric()) {
            return Err(format!(
                "关键词「{word}」不能包含符号或空格（仅限字母/数字）"
            ));
        }
    }
    Ok(keywords)
}
