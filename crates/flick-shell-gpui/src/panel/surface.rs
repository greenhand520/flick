//! 面板 Surface 相关的纯函数：插件身份与图标字节读取。

use flick_application::presenter::PanelState;
use std::sync::Arc;

/// 从 Surface 的 params 读取展示用标题与可选图标字符串。
pub fn surface_display(panel: &PanelState) -> Option<(String, Option<String>)> {
    let params = &panel.opened_surface()?.params;
    let title = params.get(flick_domain::SURFACE_TITLE_PARAM)?.clone();
    let icon = params.get(flick_domain::PLUGIN_ICON_PARAM).cloned();
    Some((title, icon))
}

/// 判断一段字节是否是可交给 SVGRenderer 的 UTF-8 SVG 文本。
///
/// 图标渲染路径只支持 SVG；应用/插件图标也可能指向 PNG 等二进制文件，
/// 若直接传给 GPUI 的 SVG 渲染器会反复打印
/// `provided data has not an UTF-8 encoding`。这里提前过滤掉非 SVG 字节。
pub(crate) fn is_svg_bytes(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

/// 读取插件图标字节：内联 `<svg>` 直接取字节，否则按相对可执行文件的路径读文件。
///
/// 只返回 SVG 文本；读取到的非 SVG 文件（例如 PNG）返回 `None`，避免 SVG
/// 渲染器报错。
pub fn plugin_icon_bytes(icon: &str) -> Option<Arc<[u8]>> {
    let trimmed = icon.trim_start();
    if trimmed.starts_with('<') {
        if !is_svg_bytes(trimmed.as_bytes()) {
            return None;
        }
        return Some(Arc::from(trimmed.as_bytes()));
    }
    let candidate = std::path::Path::new(icon);
    let path = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::env::current_exe().ok()?.parent()?.join(candidate)
    };
    let bytes = std::fs::read(path).ok()?;
    if !is_svg_bytes(&bytes) {
        return None;
    }
    Some(Arc::from(bytes))
}

