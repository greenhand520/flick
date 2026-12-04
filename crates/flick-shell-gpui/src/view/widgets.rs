use super::*;
use crate::home::parse_json_value;

/// 把设置项的输入文本转成领域值；类型不符或越界时返回 `None`。
///
/// `Bool`/`Enum` 不走文本输入，因此这里只处理其余四种。
pub(crate) fn setting_value_from_text(
    kind: &flick_domain::SettingKind,
    text: &str,
) -> Option<flick_domain::SettingValue> {
    use flick_domain::{SettingKind, SettingValue};
    match kind {
        SettingKind::Integer { min, max, step } => {
            let number = text.trim().parse::<i64>().ok()?;
            if !(*min..=*max).contains(&number) {
                return None;
            }
            if let Some(step) = step {
                if *step <= 0 || (number - min) % step != 0 {
                    return None;
                }
            }
            Some(SettingValue::Integer(number))
        }
        SettingKind::String => Some(SettingValue::String(text.to_string())),
        SettingKind::Path => Some(SettingValue::Path(text.to_string())),
        SettingKind::Json => parse_json_value(text).map(SettingValue::Json),
        SettingKind::Accelerator => {
            // 主要入口是捕获框；这里兼容手工输入，规则与 `SettingKind::validate` 一致。
            let normalized = flick_domain::normalize_shortcut(text).ok()?;
            if normalized.split('+').count() < 2 {
                return None;
            }
            Some(SettingValue::Accelerator(normalized))
        }
        SettingKind::Bool | SettingKind::Enum { .. } => None,
    }
}

/// 主页通用卡片容器：统一 13px 圆角、卡片底色与边框。
pub(crate) fn home_card(ui: &theme::UiTheme) -> Div {
    div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .p(px(12.0))
}

/// 概览页统计卡片。
pub(crate) fn stat_card(label: &'static str, value: usize, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex_1()
        .h(px(64.0))
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(
            Label::new(value.to_string())
                .text_size(px(18.0))
                .text_color(col(ui.text)),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 条形图图例项。
pub(crate) fn legend(
    color: impl Into<flick_domain::theme::ThemeColor>,
    label: &'static str,
    ui: &theme::UiTheme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .rounded(px(2.0))
                .bg(col(color.into())),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 渲染文件/图片附件 chip；没有附件时返回 `None`（完全不占高度）。
/// 按步进求下一个值；越界返回 `None`（按钮置灰、不响应点击）。
pub(crate) fn stepped_value(
    current: i64,
    step: i64,
    min: i64,
    max: i64,
    delta: i64,
) -> Option<i64> {
    let next = current.saturating_add(step.saturating_mul(delta));
    (min..=max).contains(&next).then_some(next)
}

/// 把 gpui 的一次按键归一化成快捷键字符串；缺修饰键或归一化失败返回 `None`。
///
/// `Keystroke` 自带的 `Display` 是 `ctrl-alt-space` 这种小写连字符格式，
/// 不能直接喂给 `normalize_shortcut`——必须自己拼 `Ctrl+Alt+Space`。
#[allow(dead_code)] // 仅单测使用；设置页加速键采集已随主页拆窗迁移。
pub(crate) fn accelerator_from_keystroke(keystroke: &gpui::Keystroke) -> Option<String> {
    let modifiers = &keystroke.modifiers;
    // `Fn` 不在 `normalize_shortcut` 的修饰键表里，直接拒绝。
    if modifiers.function {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push("Super");
    }
    // 至少一个修饰键，否则单键会抢走全局输入。
    if parts.is_empty() {
        return None;
    }
    parts.push(keystroke.key.as_str());
    flick_domain::normalize_shortcut(&parts.join("+")).ok()
}

pub(super) fn render_attachment_chips(
    attachments: &Attachments,
    ui: &theme::UiTheme,
    metrics: &Metrics,
) -> Option<AnyElement> {
    if attachments.is_empty() {
        return None;
    }
    let row_height = if attachments.image.is_some() {
        crate::app::ATTACHMENT_IMAGE_HEIGHT
    } else {
        crate::app::ATTACHMENT_ROW_HEIGHT
    };
    let mut row = div()
        .w_full()
        .h(px(row_height))
        .flex()
        .items_center()
        .gap(px(CHIP_GAP))
        .px(px(metrics.input_padding_h))
        .overflow_hidden();

    // 先估算图片占用的宽度，文件 chip 在剩余宽度里尽量逐个展示；放不下的
    // 文件用末尾的 `+N` 角标表示，避免一行被撑爆或直接裁切无提示。
    let mut available = metrics.width - metrics.padding_h * 2.0 - metrics.input_padding_h * 2.0;
    if attachments.image.is_some() {
        available -= ATTACHMENT_IMAGE_WIDTH + CHIP_GAP;
    }
    let visible = visible_file_count(&attachments.files, available);
    for file in attachments.files.iter().take(visible) {
        row = row.child(render_file_chip(file, ui));
    }
    let hidden = attachments.files.len().saturating_sub(visible);
    if hidden > 0 {
        row = row.child(render_overflow_chip(hidden, ui));
    }
    if let Some(image) = &attachments.image {
        row = row.child(render_image_preview(image, ui));
    }
    Some(row.into_any_element())
}

/// 方块内容与左右/上下边框的统一内边距。
pub(super) const TILE_INNER_PADDING: f32 = 6.0;
/// 方块内图标 / 文字两层之间的间距，与四周内边距保持一致。
pub(super) const TILE_LAYER_GAP: f32 = 2.0;
/// 方块内每层文字固定占用的高度。
pub(super) const TILE_TEXT_LINE_HEIGHT: f32 = 14.0;

/// 搜索框左侧放大镜图标（彩色 SVG，随二进制内嵌）。
pub(super) const SEARCH_ICON: &[u8] = include_bytes!("../../assets/search.svg");

/// 方块图标边长：把固定内边距、层间距和两行文字之外的剩余高度全部给图标，
/// 使图标、两行文字与上下边框的间距都严格等于 [`TILE_INNER_PADDING`]。
pub(super) fn tile_icon_size(tile_size: f32) -> f32 {
    (tile_size - 2.0 * TILE_INNER_PADDING - 2.0 * TILE_LAYER_GAP - 2.0 * TILE_TEXT_LINE_HEIGHT)
        .max(16.0)
}

/// 渲染内联 SVG 字节；`Image::from_bytes` 会走 gpui 的 SVG 渲染器并保留颜色。
pub(super) fn render_svg_image(bytes: &[u8], size: f32) -> AnyElement {
    let source = Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
    gpui_kit::img(source)
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// 渲染磁盘位图文件，交给 gpui 图片缓存按路径加载。
pub(super) fn render_raster_image(path: &Path, size: f32) -> AnyElement {
    gpui_kit::img(path.to_path_buf())
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// 搜索结果图标的可渲染来源。
pub(crate) enum ResultIcon {
    /// 内联或文件里的 SVG 文本；用 `gpui::img` 渲染以保留图标自身颜色。
    Svg(Arc<[u8]>),
    /// PNG/JPEG 等位图文件，交给 `gpui::img` 走图片缓存。
    Raster(PathBuf),
}

/// 把图标声明里的路径解析为本地文件；支持绝对路径、当前目录和可执行文件同目录。
pub(super) fn resolve_icon_file_path(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('<') {
        return None;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(path)))
        .filter(|candidate| candidate.is_file())
}

/// 是否是可交给图片渲染器的位图扩展名（SVG 走单独的文本路径）。
pub(super) fn is_raster_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "ico"
            )
        })
}

/// 把方块标题拆成两层：整体放得下就只占第一层；放不下时按第一个空白切分。
///
/// 应用名常见「Visual Studio Code」这类多词名称，用户要求过长时按第一个空格
/// 拆成两行；动作/插件标题走同一规则。无穷小/无空格的长标题交给 Label 截断。
pub(super) fn split_tile_title(title: &str, tile_size: f32) -> (String, String) {
    let title = title.trim();
    let available = (tile_size - 12.0).max(0.0);
    if title.is_empty() || estimated_label_width(title) <= available {
        return (title.to_string(), String::new());
    }
    if let Some((index, _)) = title.char_indices().find(|(_, ch)| ch.is_whitespace()) {
        let first = title[..index].trim();
        let second = title[index..].trim();
        if !first.is_empty() && !second.is_empty() {
            return (first.to_string(), second.to_string());
        }
    }
    (title.to_string(), String::new())
}

/// 渲染方块里的一层文字（固定高度，保证图标 + 两行文字的三层结构稳定）。
pub(super) fn render_tile_text_line(text: &str, ui: &theme::UiTheme) -> AnyElement {
    div()
        .w_full()
        .h(px(TILE_TEXT_LINE_HEIGHT))
        .px(px(TILE_INNER_PADDING))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Label::new(text.to_string())
                .text_size(px(11.0))
                .text_color(col(ui.text_muted))
                .truncate(),
        )
        .into_any_element()
}

/// 文件 chip 之间的间距。
pub(super) const CHIP_GAP: f32 = 6.0;
/// 图片预览宽度上限（逻辑像素）。
pub(super) const ATTACHMENT_IMAGE_WIDTH: f32 = 96.0;
/// chip 除文字外的固定开销（图标 + 左右内边距 + 内部间距）。
pub(super) const CHIP_BASE_WIDTH: f32 = 38.0;
/// `+N` 角标的估算宽度。
pub(super) const OVERFLOW_BADGE_WIDTH: f32 = 34.0;

/// 估算文本在 chip 里占用的宽度：ASCII 约 7px，CJK/全角约 14px。
/// 设置页枚举值的展示文案：底层仍保留 `gpui` 兼容旧配置，界面显示 `default`。
pub(crate) fn setting_variant_label(variant: &str) -> &str {
    match variant {
        "gpui" => "default",
        other => other,
    }
}

pub(super) fn estimated_label_width(label: &str) -> f32 {
    label
        .chars()
        .map(|ch| if ch.is_ascii() { 7.0 } else { 14.0 })
        .sum()
}

/// 计算一行能完整展示多少个文件 chip；至少展示第一个。
pub(super) fn visible_file_count(files: &[FileInput], available_width: f32) -> usize {
    if files.is_empty() {
        return 0;
    }
    let mut used = 0.0;
    let mut count = 0;
    for (index, file) in files.iter().enumerate() {
        let width =
            CHIP_BASE_WIDTH + estimated_label_width(&crate::input_capture::display_label(file));
        let gap = if count == 0 { 0.0 } else { CHIP_GAP };
        // 后面还有文件时预留一个 `+N` 角标的位置。
        let reserve = if index + 1 < files.len() {
            OVERFLOW_BADGE_WIDTH + CHIP_GAP
        } else {
            0.0
        };
        if count > 0 && used + gap + width + reserve > available_width {
            break;
        }
        used += gap + width;
        count += 1;
    }
    count.max(1)
}

/// 单个文件/文件夹 chip：图标 + 截断文件名（扩展名保留）。
pub(super) fn render_file_chip(file: &FileInput, ui: &theme::UiTheme) -> AnyElement {
    let icon = if file.is_dir {
        IconName::Folder
    } else {
        IconName::FileText
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .rounded_full()
        .px_2()
        .py(px(2.0))
        .bg(col(ui.surface))
        .text_color(col(ui.text))
        .child(Icon::new(icon).small().text_color(col(ui.text_muted)))
        .child(Label::new(crate::input_capture::display_label(file)))
        .into_any_element()
}

/// 超出一行时显示的 `+N` 角标。
pub(super) fn render_overflow_chip(hidden: usize, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .px_2()
        .py(px(2.0))
        .bg(col(ui.surface))
        .text_color(col(ui.text_muted))
        .text_size(px(12.0))
        .child(format!("+{hidden}"))
        .into_any_element()
}

/// 剪贴板图片预览：最大 96×64 逻辑像素，等比缩放（gpui 默认 ObjectFit::Contain）。
pub(super) fn render_image_preview(image: &ImageData, ui: &theme::UiTheme) -> AnyElement {
    let format = ImageFormat::from_mime_type(&image.mime).unwrap_or(ImageFormat::Png);
    let source = Arc::new(Image::from_bytes(format, image.bytes.clone()));
    div()
        .w(px(96.0))
        .h(px(64.0))
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(col(ui.surface))
        .child(gpui_kit::img(source).w_full().h_full())
        .into_any_element()
}

/// 按 `matched_range`（字符区间）把标题拆成「命中前 / 命中 / 命中后」三段，
/// 供结果行高亮匹配片段。区间非法（空区间、越界、`None`）时返回 `None`，
/// 调用方退回整串渲染。
pub(super) fn split_title_by_range(
    title: &str,
    range: Option<(usize, usize)>,
) -> Option<(String, String, String)> {
    let (start, end) = range?;
    let chars: Vec<char> = title.chars().collect();
    if start >= end || end > chars.len() {
        return None;
    }
    let before: String = chars[..start].iter().collect();
    let matched: String = chars[start..end].iter().collect();
    let after: String = chars[end..].iter().collect();
    Some((before, matched, after))
}

/// Surface 内一个可编辑文本节点的值快照（用于建立/同步控件）。
pub(crate) struct InputSpec {
    pub id: String,
    pub value: String,
    pub placeholder: Option<String>,
}

/// 递归收集 Surface 节点中的 Input/TextArea（含 Section/Row/Column 子节点）。
pub(crate) fn collect_inputs(nodes: &[SurfaceNode], out: &mut Vec<InputSpec>) {
    for node in nodes {
        match node {
            SurfaceNode::Input {
                id,
                value,
                placeholder,
            } => out.push(InputSpec {
                id: id.clone(),
                value: value.clone(),
                placeholder: placeholder.clone(),
            }),
            SurfaceNode::TextArea {
                id,
                value,
                placeholder,
                ..
            } => out.push(InputSpec {
                id: id.clone(),
                value: value.clone(),
                placeholder: placeholder.clone(),
            }),
            SurfaceNode::Section { children, .. }
            | SurfaceNode::Row { children, .. }
            | SurfaceNode::Column { children, .. } => collect_inputs(children, out),
            _ => {}
        }
    }
}

/// 最近使用方块的标题：直接用 Action 标题，不再用插件名。
pub(super) fn recent_tile_title(entry: &flick_domain::RecentEntry) -> String {
    entry.title.clone()
}

/// 是否应显示「正在执行」占位行；有活动调用时隐藏结果列表。
pub(super) fn should_show_running_row(active: Option<flick_domain::InvocationId>) -> bool {
    active.is_some()
}

/// 面板搜索框当前期望的灰色占位文字：优先取已打开 Surface 的声明。
pub(super) fn desired_placeholder(open: Option<&SurfaceOpen>) -> String {
    open.and_then(|o| o.search_placeholder.clone())
        .unwrap_or_else(|| "搜索".to_string())
}
