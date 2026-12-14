//! 插件图标的字节来源：内联 SVG 或磁盘上的 SVG 文件。
//!
//! 这里只管「拿到的字节是不是 SVG、从哪儿读」，把字节变成 `Image` 是渲染层的
//! 事（`flick-plugin-ui-gpui`）。

use std::sync::Arc;

/// 这段字节是不是 SVG 文本。
pub fn is_svg_bytes(bytes: &[u8]) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_svg_is_recognised() {
        assert!(is_svg_bytes(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
        // 带 BOM 与前导空白的合法输入不该被当成非 SVG。
        assert!(is_svg_bytes(
            "\u{feff}  <svg xmlns=\"http://www.w3.org/2000/svg\"/>".as_bytes()
        ));
        // XML 声明在前的写法同样常见。
        assert!(is_svg_bytes(
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        ));
    }

    #[test]
    fn non_svg_is_rejected() {
        assert!(!is_svg_bytes(b"<html></html>"));
        assert!(!is_svg_bytes(&[0xff, 0xd8, 0xff]));
    }

    #[test]
    fn inline_icon_is_taken_verbatim() {
        let bytes = plugin_icon_bytes("  <svg xmlns=\"x\"/>").expect("应识别为内联 SVG");
        assert_eq!(&*bytes, b"<svg xmlns=\"x\"/>");
    }

    #[test]
    fn inline_non_svg_yields_nothing() {
        // 内联给了 HTML 时不能把它当图标塞给 SVG 渲染器。
        assert!(plugin_icon_bytes("<html></html>").is_none());
    }

    #[test]
    fn missing_file_yields_nothing() {
        assert!(plugin_icon_bytes("/definitely/not/here.svg").is_none());
    }
}
