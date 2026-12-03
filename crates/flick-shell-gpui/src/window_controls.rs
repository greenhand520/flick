//! 独立窗窗口控制按钮的 SVG 图标。
//!
//! 图标来源：https://github.com/hardpixel/unite-shell
//! 许可：GPL-3.0

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use flick_domain::WindowControlStyle;
use gpui_kit::{Image, ImageFormat};

use crate::theme::ThemeMode;

/// 三个窗口控制按钮的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowControlKind {
    /// 最小化。
    Minimize,
    /// 最大化 / 还原。
    Maximize,
    /// 关闭。
    Close,
}

/// 一套窗口控制图标（普通态 + hover 态）。
pub(crate) struct WindowControlIconSet {
    minimize: &'static [u8],
    minimize_hover: &'static [u8],
    maximize: &'static [u8],
    maximize_hover: &'static [u8],
    close: &'static [u8],
    close_hover: &'static [u8],
}

impl WindowControlIconSet {
    /// 按按钮类别与 hover 状态取 SVG 字节。
    pub(crate) fn icon(&self, kind: WindowControlKind, hovered: bool) -> &'static [u8] {
        match (kind, hovered) {
            (WindowControlKind::Minimize, false) => self.minimize,
            (WindowControlKind::Minimize, true) => self.minimize_hover,
            (WindowControlKind::Maximize, false) => self.maximize,
            (WindowControlKind::Maximize, true) => self.maximize_hover,
            (WindowControlKind::Close, false) => self.close,
            (WindowControlKind::Close, true) => self.close_hover,
        }
    }

    /// 把当前图标包装成 GPUI 图片资源。
    ///
    /// 不能使用 `Icon::data()`：该路径会把 SVG 当作 alpha mask 再用主题色
    /// 整体染色，导致原 SVG 的多色与重叠图形丢失。`img()` 走
    /// `render_single_frame`，会保留 SVG 自身颜色。
    pub(crate) fn image(&self, kind: WindowControlKind, hovered: bool) -> Arc<Image> {
        let bytes = self.icon(kind, hovered);
        Arc::new(Image {
            format: ImageFormat::Svg,
            bytes: bytes.to_vec(),
            id: image_id(bytes),
        })
    }

    #[cfg(test)]
    fn minimize(&self) -> &'static [u8] {
        self.minimize
    }
}

/// 为编译期固定的 SVG 字节生成稳定缓存 id。
fn image_id(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// 声明一套编译期资源。
macro_rules! icon_set {
    ($name:ident, $dir:literal) => {
        static $name: WindowControlIconSet = WindowControlIconSet {
            minimize: include_bytes!(concat!("../assets/window-controls/", $dir, "/minimize.svg")),
            minimize_hover: include_bytes!(concat!(
                "../assets/window-controls/",
                $dir,
                "/minimize-hover.svg"
            )),
            maximize: include_bytes!(concat!("../assets/window-controls/", $dir, "/maximize.svg")),
            maximize_hover: include_bytes!(concat!(
                "../assets/window-controls/",
                $dir,
                "/maximize-hover.svg"
            )),
            close: include_bytes!(concat!("../assets/window-controls/", $dir, "/close.svg")),
            close_hover: include_bytes!(concat!(
                "../assets/window-controls/",
                $dir,
                "/close-hover.svg"
            )),
        };
    };
}

icon_set!(ADWAITA_DARK, "adwaita/dark");
icon_set!(ADWAITA_LIGHT, "adwaita/light");
icon_set!(BREEZE, "breeze");
icon_set!(MATERIA_DARK, "materia/dark");
icon_set!(MATERIA_LIGHT, "materia/light");
icon_set!(OSX_ARC, "osx-arc");
icon_set!(VIMIX, "vimix");
icon_set!(WHITESUR_DARK, "whitesur/dark");
icon_set!(WHITESUR_LIGHT, "whitesur/light");
icon_set!(WINDWOOD, "windwood");

/// 按桌面环境推断 `auto` 对应的具体风格。
///
/// 优先级：macOS → osx-arc；desktop 含 ubuntu → windwood；含 gnome → adwaita；
/// 含 kde/plasma → breeze；`/etc/os-release` 的 ID 含 ubuntu → windwood；
/// 否则 gpui 内置图标。
pub(crate) fn detect_auto_style(
    is_macos: bool,
    desktop: Option<&str>,
    os_id: Option<&str>,
) -> WindowControlStyle {
    if is_macos {
        return WindowControlStyle::OsxArc;
    }
    let desktop = desktop.unwrap_or_default().to_ascii_lowercase();
    if desktop.contains("ubuntu") {
        return WindowControlStyle::Windwood;
    }
    if desktop.contains("gnome") {
        return WindowControlStyle::Adwaita;
    }
    if desktop.contains("kde") || desktop.contains("plasma") {
        return WindowControlStyle::Breeze;
    }
    let os_id = os_id.unwrap_or_default().to_ascii_lowercase();
    if os_id.contains("ubuntu") {
        return WindowControlStyle::Windwood;
    }
    WindowControlStyle::Gpui
}

/// 读取当前进程环境并推断 `auto` 的具体风格。
pub(crate) fn detect_auto_style_from_env() -> WindowControlStyle {
    let mut desktop_parts = Vec::new();
    if let Ok(value) = std::env::var("XDG_CURRENT_DESKTOP") {
        desktop_parts.push(value);
    }
    if let Ok(value) = std::env::var("XDG_SESSION_DESKTOP") {
        desktop_parts.push(value);
    }
    let desktop = desktop_parts.join(":");
    let os_id = std::fs::read_to_string("/etc/os-release").ok();
    detect_auto_style(
        cfg!(target_os = "macos"),
        Some(desktop.as_str()),
        os_id.as_deref(),
    )
}

/// 解析风格对应的图标集；`gpui` 返回 `None`，表示使用内置图标。
pub(crate) fn icon_set(
    style: WindowControlStyle,
    theme: ThemeMode,
) -> Option<&'static WindowControlIconSet> {
    match style {
        WindowControlStyle::Gpui => None,
        WindowControlStyle::Auto => icon_set(detect_auto_style_from_env(), theme),
        WindowControlStyle::Adwaita => Some(match theme {
            ThemeMode::Dark => &ADWAITA_DARK,
            ThemeMode::Light => &ADWAITA_LIGHT,
        }),
        WindowControlStyle::Materia => Some(match theme {
            ThemeMode::Dark => &MATERIA_DARK,
            ThemeMode::Light => &MATERIA_LIGHT,
        }),
        WindowControlStyle::WhiteSur => Some(match theme {
            ThemeMode::Dark => &WHITESUR_DARK,
            ThemeMode::Light => &WHITESUR_LIGHT,
        }),
        WindowControlStyle::Breeze => Some(&BREEZE),
        WindowControlStyle::OsxArc => Some(&OSX_ARC),
        WindowControlStyle::Vimix => Some(&VIMIX),
        WindowControlStyle::Windwood => Some(&WINDWOOD),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::WindowControlStyle;

    #[test]
    fn detect_auto_prefers_macos() {
        assert_eq!(
            detect_auto_style(true, Some("GNOME"), Some("ubuntu")),
            WindowControlStyle::OsxArc
        );
    }

    #[test]
    fn detect_auto_maps_ubuntu_to_windwood() {
        assert_eq!(
            detect_auto_style(false, Some("ubuntu:GNOME"), None),
            WindowControlStyle::Windwood
        );
    }

    #[test]
    fn detect_auto_maps_gnome_to_adwaita() {
        assert_eq!(
            detect_auto_style(false, Some("GNOME"), None),
            WindowControlStyle::Adwaita
        );
    }

    #[test]
    fn detect_auto_maps_kde_to_breeze() {
        assert_eq!(
            detect_auto_style(false, Some("KDE"), None),
            WindowControlStyle::Breeze
        );
        assert_eq!(
            detect_auto_style(false, Some("plasma"), None),
            WindowControlStyle::Breeze
        );
    }

    #[test]
    fn detect_auto_falls_back_to_gpui() {
        assert_eq!(
            detect_auto_style(false, Some("sway"), Some("arch")),
            WindowControlStyle::Gpui
        );
    }

    #[test]
    fn gpui_style_has_no_icon_set() {
        assert!(icon_set(WindowControlStyle::Gpui, crate::theme::ThemeMode::Dark).is_none());
    }

    #[test]
    fn themed_styles_switch_with_theme() {
        let dark = icon_set(WindowControlStyle::Adwaita, crate::theme::ThemeMode::Dark).unwrap();
        let light = icon_set(WindowControlStyle::Adwaita, crate::theme::ThemeMode::Light).unwrap();
        assert_ne!(dark.minimize(), light.minimize());
        let breeze_dark =
            icon_set(WindowControlStyle::Breeze, crate::theme::ThemeMode::Dark).unwrap();
        let breeze_light =
            icon_set(WindowControlStyle::Breeze, crate::theme::ThemeMode::Light).unwrap();
        assert_eq!(breeze_dark.minimize(), breeze_light.minimize());
    }

    #[test]
    fn every_style_resolves_to_three_icons() {
        for style in [
            WindowControlStyle::Adwaita,
            WindowControlStyle::Breeze,
            WindowControlStyle::Materia,
            WindowControlStyle::OsxArc,
            WindowControlStyle::Vimix,
            WindowControlStyle::WhiteSur,
            WindowControlStyle::Windwood,
        ] {
            for theme in [
                crate::theme::ThemeMode::Dark,
                crate::theme::ThemeMode::Light,
            ] {
                let set = icon_set(style, theme).unwrap_or_else(|| panic!("missing {style:?}"));
                assert!(!set.icon(WindowControlKind::Minimize, false).is_empty());
                assert!(!set.icon(WindowControlKind::Maximize, false).is_empty());
                assert!(!set.icon(WindowControlKind::Close, false).is_empty());
                assert_ne!(
                    set.icon(WindowControlKind::Close, false),
                    set.icon(WindowControlKind::Close, true)
                );
            }
        }
    }

    #[test]
    fn custom_icons_are_svg_images_with_stable_ids() {
        let set = icon_set(WindowControlStyle::Adwaita, crate::theme::ThemeMode::Dark).unwrap();
        let image = set.image(WindowControlKind::Close, false);
        assert_eq!(image.format, ImageFormat::Svg);
        assert!(!image.bytes.is_empty());
        assert_eq!(image.id, set.image(WindowControlKind::Close, false).id);
    }
}
