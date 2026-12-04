//! 面板 Surface 相关的纯函数：活动 Surface 判定、插件身份与图标字节读取。

use flick_application::presenter::PanelState;
use flick_domain::SurfaceContent;
use std::sync::Arc;

/// 若最近一次调用打开了 Surface，返回其内容。
pub fn active_surface(panel: &PanelState) -> Option<&SurfaceContent> {
    let open = panel.opened_surface()?;
    // body 非空，或仅有标题（title-only）的 Surface 也可渲染。
    (!open.content.body.is_empty() || open.content.title.is_some()).then_some(&open.content)
}

/// 从 Surface 的 params 读取展示用插件标识（名称, 可选图标字符串）。
pub fn surface_display(panel: &PanelState) -> Option<(String, Option<String>)> {
    let params = &panel.opened_surface()?.params;
    let name = params.get("__flick.plugin_name")?.clone();
    let icon = params.get("__flick.plugin_icon").cloned();
    Some((name, icon))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::tests::{enter_surface_session, state};
    use crate::{Metrics, UiEvent, desired_size};
    use flick_domain::{HostToUi, SURFACE_SCHEMA_VERSION, SurfaceNode, SurfaceSessionId};
    use std::time::Instant;

    #[test]
    fn surface_display_reads_injected_params() {
        let mut panel = PanelState::new();
        let mut params = std::collections::BTreeMap::new();
        params.insert("__flick.plugin_name".to_string(), "Clipboard".to_string());
        params.insert("__flick.plugin_icon".to_string(), "<svg/>".to_string());
        panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "flick.plugin.page".into(),
                session_id: SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: 1,
                    title: None,
                    body: vec![],
                },
                needs_search: true,
                plugin_id: Some("demo".into()),
                params,
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            true,
            Instant::now(),
        );
        assert_eq!(
            surface_display(&panel),
            Some(("Clipboard".to_string(), Some("<svg/>".to_string())))
        );
    }

    #[test]
    fn plugin_icon_bytes_accepts_inline_svg() {
        assert_eq!(
            plugin_icon_bytes("<svg xmlns=\"x\"></svg>").map(|b| b.to_vec()),
            Some(b"<svg xmlns=\"x\"></svg>".to_vec())
        );
    }

    #[test]
    fn plugin_icon_bytes_rejects_missing_file() {
        assert!(plugin_icon_bytes("does/not/exist.svg").is_none());
    }

    #[test]
    fn plugin_icon_bytes_rejects_non_svg_bytes() {
        // 图标路径只支持 SVG；PNG 等二进制数据必须被过滤，避免 SVG 渲染器报错。
        assert!(!is_svg_bytes(b"\x89PNG\r\n\x1a\n"));
        assert!(is_svg_bytes(b"<svg xmlns=\"x\"></svg>"));
        assert!(is_svg_bytes(b"\xef\xbb\xbf<svg></svg>"));
    }

    #[test]
    fn active_surface_none_without_outcome() {
        let s = state();
        assert!(active_surface(&s.panel).is_none());
    }

    #[test]
    fn desired_size_uses_surface_estimate() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: 1,
                    title: None,
                    body: vec![SurfaceNode::Heading {
                        id: None,
                        text: "系统信息".into(),
                    }],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        assert!(active_surface(&s.panel).is_some());
        // `needs_search=false`：主搜索框隐藏，高度不再包含 input_height。
        let (_w, h) = desired_size(&s, &Metrics::default());
        assert!(h > 0.0 && h <= Metrics::default().panel_max_height);
    }

    #[test]
    fn active_surface_some_with_title_only() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: SURFACE_SCHEMA_VERSION,
                    title: Some("系统信息".into()),
                    body: vec![],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        // 仅有标题、body 为空的 Surface 也应可渲染。
        assert!(active_surface(&s.panel).is_some());
    }

    #[test]
    fn active_surface_none_with_empty_body() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: SURFACE_SCHEMA_VERSION,
                    title: None,
                    body: vec![],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        assert!(active_surface(&s.panel).is_none());
    }

    #[test]
    fn surface_updated_for_panel_session_updates_content() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);
        assert_eq!(s.panel.surface_session(), Some(session));

        let updated = crate::panel::tests::surface_with_text("new");
        let effects = s.update(UiEvent::Host(HostToUi::SurfaceUpdated {
            session_id: session,
            content: updated.clone(),
        }));
        assert!(effects.is_empty());
        assert_eq!(active_surface(&s.panel), Some(&updated));
    }

    #[test]
    fn surface_updated_other_session_is_ignored() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        crate::panel::tests::enter_surface_session(&mut s, session, false);
        let before = active_surface(&s.panel).cloned();

        let effects = s.update(UiEvent::Host(HostToUi::SurfaceUpdated {
            session_id: SurfaceSessionId::new(),
            content: crate::panel::tests::surface_with_text("other"),
        }));
        assert!(effects.is_empty());
        assert_eq!(active_surface(&s.panel), before.as_ref());
    }
}
