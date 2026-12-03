//! 宿主主题解析：读取设置、加载主题包、读取 GNOME 系统强调色。

use flick_domain::settings::{SettingKey, SettingNamespace, SettingValue};
use flick_domain::theme::{AccentSource, ThemeColor, ThemeSnapshot};
use flick_domain::ThemeMode;
use flick_settings::theme::{ThemeLibrary, DEFAULT_THEME_ID};

/// 读取当前设置并构造完整主题快照。
pub fn snapshot(
    dirs: &flick_data::DataDirectories,
    service: &flick_settings::SettingsService,
) -> ThemeSnapshot {
    let name_key = SettingKey::new(SettingNamespace::Core, "theme.name");
    let id = match service.resolved(&name_key) {
        Ok(SettingValue::Enum(value)) if !value.is_empty() => value,
        _ => DEFAULT_THEME_ID.to_string(),
    };
    let mode_key = SettingKey::new(SettingNamespace::Core, "theme.mode");
    let mode = match service.resolved(&mode_key) {
        Ok(SettingValue::Enum(value)) if value == "light" => ThemeMode::Light,
        _ => ThemeMode::Dark,
    };
    let library = ThemeLibrary::new(dirs.config_root().join("theme"));
    let pack = library.load_or_default(&id);
    let mut snapshot = ThemeSnapshot {
        pack,
        mode,
        accent_override: None,
        accent_source: AccentSource::Theme,
    };
    if snapshot.pack.id == DEFAULT_THEME_ID
        && is_gnome_desktop(
            std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
            std::env::var("XDG_SESSION_DESKTOP").ok().as_deref(),
        )
    {
        if let Some(accent) = gnome_accent() {
            snapshot.accent_override = Some(accent);
            snapshot.accent_source = AccentSource::Gnome;
        }
    }
    snapshot
}

/// 读取 GNOME 系统强调色；命令不存在或失败时返回 None。
pub fn gnome_accent() -> Option<ThemeColor> {
    let output = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "accent-color"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let name = raw.trim().trim_matches(['\'', '"']).to_ascii_lowercase();
    map_gnome_accent(&name)
}

/// 判断当前桌面是否为 GNOME。
pub fn is_gnome_desktop(current: Option<&str>, session: Option<&str>) -> bool {
    [current, session]
        .into_iter()
        .flatten()
        .any(|value| value.to_ascii_lowercase().contains("gnome"))
}

/// 9 个 GNOME 强调色名映射。
pub fn map_gnome_accent(name: &str) -> Option<ThemeColor> {
    Some(match name {
        "blue" => ThemeColor::rgb(0x35, 0x84, 0xe4),
        "teal" => ThemeColor::rgb(0x21, 0x90, 0xa4),
        "green" => ThemeColor::rgb(0x3a, 0x94, 0x4a),
        "yellow" => ThemeColor::rgb(0xc8, 0x88, 0x00),
        "orange" => ThemeColor::rgb(0xed, 0x5b, 0x00),
        "red" => ThemeColor::rgb(0xe6, 0x2d, 0x42),
        "pink" => ThemeColor::rgb(0xd5, 0x61, 0x99),
        "purple" => ThemeColor::rgb(0x91, 0x41, 0xac),
        "slate" => ThemeColor::rgb(0x6f, 0x83, 0x96),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnome_desktop_detection() {
        assert!(is_gnome_desktop(Some("ubuntu:GNOME"), None));
        assert!(is_gnome_desktop(None, Some("GNOME-Classic")));
        assert!(!is_gnome_desktop(Some("KDE"), None));
        assert!(!is_gnome_desktop(Some("sway"), None));
    }

    #[test]
    fn gnome_accent_maps_nine_names() {
        for name in ["blue", "teal", "green", "yellow", "orange", "red", "pink", "purple", "slate"] {
            assert!(map_gnome_accent(name).is_some(), "{name}");
        }
        assert!(map_gnome_accent("unknown").is_none());
        assert_eq!(map_gnome_accent("red"), Some(flick_domain::theme::ThemeColor::rgb(230, 45, 66)));
    }
}
