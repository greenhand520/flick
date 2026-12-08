//! 托盘图标的跨平台契约与纯逻辑。

use tokio::sync::mpsc::UnboundedSender;

/// 托盘图标在 DBus 上的稳定标识。
pub const TRAY_ID: &str = "flick";
/// 托盘图标的展示名称。
pub const TRAY_TITLE: &str = "Flick";
/// 托盘图标边长（像素）。
pub const ICON_SIZE: u32 = 32;
/// 应用版本号（取自 Cargo 包版本，用于「关于」菜单项展示）。
pub const TRAY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 托盘图标触发的用户意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    /// 左键单击图标：唤起搜索面板。
    Activate,
    /// 菜单「主页」（占位）。
    Home,
    /// 菜单「设置…」（占位）。
    Settings,
    /// 菜单「关于…」（占位）。
    About,
    /// 菜单「退出」。
    Quit,
}

/// 一条菜单项的展示规格；`id` 为 `None` 时是分隔符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemSpec {
    pub id: Option<&'static str>,
    pub label: String,
}

/// 从原 `tray.rs:47-79` 迁移。
pub fn menu_spec() -> Vec<MenuItemSpec> {
    vec![
        MenuItemSpec {
            id: Some("show"),
            label: "显示".to_string(),
        },
        MenuItemSpec {
            id: None,
            label: String::new(),
        },
        MenuItemSpec {
            id: Some("home"),
            label: "主页".to_string(),
        },
        MenuItemSpec {
            id: Some("settings"),
            label: "设置".to_string(),
        },
        MenuItemSpec {
            id: Some("about"),
            label: format!("关于（v{TRAY_VERSION}）"),
        },
        MenuItemSpec {
            id: None,
            label: String::new(),
        },
        MenuItemSpec {
            id: Some("quit"),
            label: "退出".to_string(),
        },
    ]
}

/// 从原 `tray.rs:82-91` 迁移。
pub fn map_menu_click(id: &str) -> Option<TrayEvent> {
    match id {
        "show" => Some(TrayEvent::Activate),
        "home" => Some(TrayEvent::Home),
        "settings" => Some(TrayEvent::Settings),
        "about" => Some(TrayEvent::About),
        "quit" => Some(TrayEvent::Quit),
        _ => None,
    }
}

/// 从原 `tray.rs:96-110` 迁移。
pub fn argb_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(expected);
    for pixel in rgba.as_chunks::<4>().0 {
        // [r, g, b, a] -> [a, r, g, b]，即 ARGB32 network byte order。
        out.push(pixel[3]);
        out.push(pixel[0]);
        out.push(pixel[1]);
        out.push(pixel[2]);
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    #[error("托盘已禁用（FLICK_DISABLE_TRAY）")]
    Disabled,
}

/// `FLICK_DISABLE_TRAY` 未设置时启用。
pub fn tray_enabled() -> bool {
    std::env::var_os("FLICK_DISABLE_TRAY").is_none()
}

pub trait TrayService: Send + Sync {
    fn spawn(&self, events: UnboundedSender<TrayEvent>) -> Result<(), TrayError>;
}
