use super::*;
use crate::panel::input_capture::display_label;

/// 把 gpui 的一次按键归一化成快捷键字符串；缺修饰键或归一化失败返回 `None`。
///
/// `Keystroke` 自带的 `Display` 是 `ctrl-alt-space` 这种小写连字符格式，
/// 不能直接喂给 `normalize_shortcut`——必须自己拼 `Ctrl+Alt+Space`。
#[allow(dead_code)] // 仅单测使用；设置页加速键采集已随主页拆窗迁移。

pub(super) fn render_attachment_chips(
    attachments: &Attachments,
    ui: &theme::UiTheme,
    metrics: &Metrics,
) -> Option<AnyElement> {
    if attachments.is_empty() {
        return None;
    }
    let row_height = if attachments.image.is_some() {
        ATTACHMENT_IMAGE_HEIGHT
    } else {
        ATTACHMENT_ROW_HEIGHT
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

/// 搜索框左侧放大镜图标（单色，渲染时按主题色蒙版染色）。
pub(super) const SEARCH_ICON: &[u8] = include_bytes!("../../assets/search_icon.svg");

/// 方块图标边长：把固定内边距、层间距和两行文字之外的剩余高度全部给图标，
/// 使图标、两行文字与上下边框的间距都严格等于 [`TILE_INNER_PADDING`]。
pub(super) fn tile_icon_size(tile_size: f32) -> f32 {
    (tile_size - 2.0 * TILE_INNER_PADDING - 2.0 * TILE_LAYER_GAP - 2.0 * TILE_TEXT_LINE_HEIGHT)
        .max(16.0)
}

/// 渲染内联 SVG 字节；`Image::from_bytes` 会走 gpui 的 SVG 渲染器并保留颜色。
pub(super) fn render_svg_image(bytes: &[u8], size: f32) -> AnyElement {
    let source = Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
    img(source)
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// 渲染单色 SVG 图标：只取 SVG 的 alpha 通道做蒙版，再用 `text_color` 染色。
///
/// 与 [`render_svg_image`] 相对：后者保留 SVG 自带的 RGB（插件彩色图标），
/// 这里丢弃 RGB，适合跟随主题变色的小图标（搜索放大镜等）。
pub(super) fn render_svg_masked(
    bytes: &'static [u8],
    size: f32,
    color: impl Into<Hsla>,
) -> AnyElement {
    svg()
        .data(bytes)
        .size(px(size))
        .text_color(color)
        .into_any_element()
}

/// 渲染磁盘位图文件，交给 gpui 图片缓存按路径加载。
pub(super) fn render_raster_image(path: &Path, size: f32) -> AnyElement {
    img(path.to_path_buf())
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
        let width = CHIP_BASE_WIDTH + estimated_label_width(&display_label(file));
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
        .child(Label::new(display_label(file)))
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
        .child(img(source).w_full().h_full())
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

#[cfg(test)]
mod tests {
    // 不 `use super::*`：父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进作用域，
    // 令内置 `#[test]` 解析到该宏并递归爆栈（见 gpui-kit 文档）。
    use super::{
        desired_placeholder, estimated_label_width, is_raster_image_path, recent_tile_title,
        should_show_running_row, split_tile_title, split_title_by_range, tile_icon_size,
        visible_file_count,
    };
    use flick_domain::{FileInput, SurfaceOpen};
    use std::path::Path;

    pub(crate) fn file(name: &str) -> FileInput {
        FileInput {
            uri: format!("file:///tmp/{name}"),
            display_name: name.into(),
            extension: name.rsplit_once('.').map(|(_, ext)| ext.to_string()),
            is_dir: false,
            mime: None,
        }
    }

    #[test]
    fn desired_placeholder_uses_opened_surface_or_default() {
        assert_eq!(desired_placeholder(None::<&SurfaceOpen>), "搜索");
        let open = SurfaceOpen {
            surface_id: "s".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            content: flick_domain::SurfaceContent {
                schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
                title: None,
                body: Vec::new(),
            },
            needs_search: true,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: Some("找文件…".into()),
        };
        assert_eq!(desired_placeholder(Some(&open)), "找文件…");
    }

    #[test]
    fn visible_file_count_shows_all_when_width_allows() {
        let files = vec![file("a.txt"), file("b.txt"), file("c.txt")];
        assert_eq!(visible_file_count(&files, 800.0), 3);
    }

    #[test]
    fn visible_file_count_keeps_first_and_reports_overflow() {
        let files = vec![
            file("a-very-long-file-name.txt"),
            file("b-very-long-file-name.txt"),
            file("c-very-long-file-name.txt"),
        ];
        assert_eq!(visible_file_count(&files, 120.0), 1);
    }

    #[test]
    fn estimated_label_width_treats_cjk_as_double_width() {
        assert!(estimated_label_width("截图.png") > estimated_label_width("ab.png"));
    }

    #[test]
    fn split_tile_title_keeps_short_name_on_one_line() {
        assert_eq!(
            split_tile_title("Firefox", 86.5),
            ("Firefox".to_string(), String::new())
        );
    }

    #[test]
    fn split_tile_title_splits_long_name_on_first_space() {
        assert_eq!(
            split_tile_title("Visual Studio Code", 86.5),
            ("Visual".to_string(), "Studio Code".to_string())
        );
    }

    #[test]
    fn split_tile_title_without_space_stays_on_first_line() {
        assert_eq!(
            split_tile_title("一个非常非常长的无空格标题", 40.0),
            ("一个非常非常长的无空格标题".to_string(), String::new())
        );
    }

    #[test]
    fn tile_icon_size_leaves_equal_padding_and_layer_gaps() {
        // 86.5 - 2*6(padding) - 2*2(layer gap) - 2*14(text) = 42.5
        assert!((tile_icon_size(86.5) - 42.5).abs() < 0.001);
        // 极端窄方块下图标不再继续压缩到不可见。
        assert_eq!(tile_icon_size(56.0), 16.0);
    }

    #[test]
    fn recent_tile_uses_action_title() {
        let entry = flick_domain::RecentEntry {
            action_id: flick_domain::ActionId::from_static("demo.a"),
            title: "A".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 0,
        };
        assert_eq!(recent_tile_title(&entry), "A");
    }

    #[test]
    fn running_invocation_hides_result_rows() {
        assert!(should_show_running_row(Some(
            flick_domain::InvocationId::new()
        )));
        assert!(!should_show_running_row(None));
    }

    #[test]
    fn raster_image_path_recognizes_common_bitmap_extensions() {
        assert!(is_raster_image_path(Path::new("/tmp/firefox.PNG")));
        assert!(is_raster_image_path(Path::new("/tmp/icon.jpeg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon.svg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon")));
    }

    #[test]
    fn split_title_by_range_splits_middle() {
        let split = split_title_by_range("系统信息面板", Some((2, 4)));
        assert_eq!(
            split,
            Some(("系统".to_string(), "信息".to_string(), "面板".to_string()))
        );
    }

    #[test]
    fn split_title_by_range_handles_prefix_and_suffix() {
        assert_eq!(
            split_title_by_range("abc", Some((0, 1))),
            Some((String::new(), "a".to_string(), "bc".to_string()))
        );
        assert_eq!(
            split_title_by_range("abc", Some((2, 3))),
            Some(("ab".to_string(), "c".to_string(), String::new()))
        );
    }

    #[test]
    fn split_title_by_range_rejects_invalid_ranges() {
        assert_eq!(split_title_by_range("abc", None), None);
        assert_eq!(split_title_by_range("abc", Some((1, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((2, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((0, 4))), None);
        // 按字符而非字节切分：中文 2 个字符 = 6 字节，区间仍按字符计。
        assert_eq!(
            split_title_by_range("中文标题", Some((0, 2))),
            Some((String::new(), "中文".to_string(), "标题".to_string()))
        );
    }
}
