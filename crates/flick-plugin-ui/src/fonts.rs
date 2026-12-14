//! UI 字体族探测：挑一个**真实装在这台机器上**的族名。
//!
//! gpui-kit 默认的 `.SystemUIFont` 是 macOS 别名，Linux 上不存在，会触发
//! `gpui::text_system: failed to load font ...: no font found` 告警。宿主与插件
//! 进程各起一次、各探一次——成本只有几次 `fc-match`，探测结果缓存一次即可。
//!
//! 探测结果**不保证两个进程一致**（换机器、字体包不同、fontconfig 缓存状态不同），
//! 所以宿主会把结论经 [`flick_plugin_protocol::SurfaceStyle::font_family`] 带给
//! 插件进程，插件不自己再探一遍。
//!
//! 只有 `fc-match` 与环境变量，没有 gpui，所以放在本 crate：宿主与插件进程
//! 都能直接调，不必各自复制一份候选表。

/// 解析一个 fontconfig 族的首选名称（`fc-match` 输出的第一个族名）。
fn fc_family(query: &str) -> Option<String> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{family}", query])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.split(',')
        .next()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// 该族是否**精确安装**（`fc-match` 未回退到别的族名）。
fn font_installed(family: &str) -> bool {
    fc_family(family)
        .map(|resolved| resolved.eq_ignore_ascii_case(family))
        .unwrap_or(false)
}

fn resolve_font(candidates: &[&str], generic: &str) -> String {
    candidates
        .iter()
        .find(|family| font_installed(family))
        .map(|family| (*family).to_string())
        .or_else(|| fc_family(generic))
        .unwrap_or_else(|| generic.to_string())
}

/// UI 无衬线字体族。gpui-kit 默认的 `.SystemUIFont` 是 macOS 别名，Linux 上不存在，
/// 会触发 `gpui::text_system: failed to load font ...: no font found` 告警；这里探测
/// 一个真实安装的族（优先含 CJK 的 Noto Sans CJK，避免中文缺字）。
pub fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        resolve_font(
            &[
                "Noto Sans CJK SC",
                "Noto Sans",
                "Adwaita Sans",
                "DejaVu Sans",
                "Liberation Sans",
            ],
            "sans-serif",
        )
    })
}

/// UI 等宽字体族（同样避免 `.SystemUIFont` 之类不存在的别名）。
pub fn ui_mono_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        resolve_font(
            &[
                "Noto Sans Mono CJK SC",
                "Noto Sans Mono",
                "Adwaita Mono",
                "DejaVu Sans Mono",
                "Liberation Mono",
            ],
            "monospace",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_families_are_never_empty() {
        // `fc-match` 不可用时也必须退到通用族名，否则 gpui 会拿空字符串去查字体。
        assert!(!ui_font_family().is_empty());
        assert!(!ui_mono_font_family().is_empty());
    }

    #[test]
    fn probing_is_cached() {
        // 两次调用必须拿到同一个指针：探测要 spawn `fc-match`，每帧重探会卡帧。
        assert!(std::ptr::eq(ui_font_family(), ui_font_family()));
        assert!(std::ptr::eq(ui_mono_font_family(), ui_mono_font_family()));
    }
}
