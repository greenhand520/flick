//! Portal 会话生命周期类型。

use serde::{Deserialize, Serialize};
use std::fmt;

pub mod client;
pub mod intent;
pub mod state;

mod adapter;
mod events;
mod inner;
mod recovery;
mod session;
#[cfg(test)]
mod tests;
mod unavailable;

pub use adapter::ShortcutAdapter;
pub use intent::IntentSink;

pub use state::{ShortcutSnapshot, ShortcutState};

/// 可被注入的全局快捷键服务（状态机门面）。
#[async_trait::async_trait]
pub trait ShortcutService: Send + Sync {
    async fn state(&self) -> ShortcutState;
    async fn initialize(&self) -> Result<ShortcutSnapshot, ShortcutError>;
    async fn configure_search_shortcut(
        &self,
        preferred_trigger: &str,
    ) -> Result<ShortcutBinding, ShortcutError>;
    async fn bind_all(
        &self,
        specs: Vec<ShortcutBinding>,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError>;
    async fn bindings(&self) -> Vec<ShortcutBinding>;
    async fn toggle_search_trigger(&self) -> Option<String>;
    async fn release_session(&self) -> Result<ShortcutSnapshot, ShortcutError>;
    async fn reconnect(&self) -> Result<ShortcutSnapshot, ShortcutError>;
    async fn diagnostics(&self) -> ShortcutSnapshot;
    async fn shutdown(&self);
}

/// 关于 show-search 快捷键绑定的信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutBinding {
    pub id: String,
    pub description: String,
    pub preferred_trigger: String,
    pub actual_trigger: Option<String>,
}

/// 来自 Portal 的激活事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutActivation {
    pub shortcut_id: String,
    pub activation_token: Option<String>,
}

/// 来自 Portal/快捷键操作的错误。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ShortcutError {
    /// Portal 接口不可用。
    Unavailable { reason: String },
    /// 用户取消了绑定对话框。
    UserCancelled,
    /// Portal 请求在未完成绑定的情况下结束。
    RequestEnded { reason: String },
    /// 会话或传输错误（可恢复）。
    SessionError { reason: String },
    /// 内部错误。
    Internal { message: String },
}

impl ShortcutError {
    /// 用于诊断的、面向操作员的稳定类别。
    pub fn category(&self) -> &'static str {
        match self {
            Self::Unavailable { .. } => "unavailable",
            Self::UserCancelled => "user_cancelled",
            Self::RequestEnded { .. } => "request_ended",
            Self::SessionError { .. } => "session",
            Self::Internal { .. } => "internal",
        }
    }

    /// 不含用户载荷的可读错误消息。
    pub fn diagnostic_message(&self) -> String {
        match self {
            Self::Unavailable { reason }
            | Self::RequestEnded { reason }
            | Self::SessionError { reason }
            | Self::Internal { message: reason } => reason.clone(),
            Self::UserCancelled => "User cancelled shortcut configuration".into(),
        }
    }
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable { reason } => write!(f, "Portal unavailable: {reason}"),
            Self::UserCancelled => write!(f, "User cancelled shortcut configuration"),
            Self::RequestEnded { reason } => {
                write!(f, "Shortcut request ended: {reason}")
            }
            Self::SessionError { reason } => write!(f, "Session error: {reason}"),
            Self::Internal { message } => write!(f, "Internal error: {message}"),
        }
    }
}

impl std::error::Error for ShortcutError {}

// 以函数形式定义快捷键（Rust 不支持 const String）。
pub fn toggle_search_shortcut_id() -> &'static str {
    "toggle-search"
}

pub fn toggle_search_shortcut_description() -> &'static str {
    "切换 Flick 搜索面板"
}

/// 切换搜索面板的默认首选触发器。
///
/// 设置系统是唯一真相（`core.shortcut.toggle_search`）；本函数只作为
/// 「系统未注册、库里也未配置」时的兜底（首次安装会用它自动注册）。
pub fn toggle_search_preferred_trigger() -> &'static str {
    "Alt+Space"
}

/// 把面向前端的快捷键串（如 `Alt+Space`、`Ctrl+Shift+T`）转换成
/// `org.freedesktop.portal.GlobalShortcuts` 的 `preferred_trigger` 格式。
///
/// Portal 规定触发器名必须符合 shortcuts XDG 规范：修饰键使用大写 XKB 名称
/// （`CTRL` / `ALT` / `SHIFT` / `LOGO`），主键使用 xkbcommon keysym 名
/// （如 `space`、`t`、`Return`），以 `+` 连接，例如 `ALT+space`。
/// 若不按此格式发送（例如直接发 `Alt+Space`），GNOME 会创建快捷项但不为其
/// 赋值任何触发器，最终 dconf 里没有 `shortcuts` 字段。
pub fn accelerator_to_portal_trigger(accelerator: &str) -> Option<String> {
    let parts: Vec<&str> = accelerator
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let (key, modifiers) = parts.split_last()?;
    if modifiers.is_empty() {
        // Portal 要求必须至少有一个修饰键。
        return None;
    }
    let order = ["CTRL", "ALT", "SHIFT", "LOGO"];
    let mut canonical: Vec<&'static str> = Vec::new();
    for modifier in modifiers {
        let name = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "CTRL",
            "alt" => "ALT",
            "shift" => "SHIFT",
            "super" | "meta" | "logo" | "win" => "LOGO",
            _ => return None,
        };
        if !canonical.contains(&name) {
            canonical.push(name);
        }
    }
    canonical.sort_by_key(|name| {
        order
            .iter()
            .position(|item| item == name)
            .unwrap_or(order.len())
    });
    let mut output: Vec<String> = canonical.into_iter().map(str::to_string).collect();
    output.push(portal_keysym_name(key)?);
    Some(output.join("+"))
}

/// 把 Portal / GTK 形式的触发器（如 `ALT+space` 或 `<Control><Alt>h`）
/// 归一化成面向前端的快捷键串（如 `Alt+Space`、`Ctrl+Alt+H`）。
///
/// Portal 返回的 `trigger_description` 既可能是规范格式，也可能是 GTK
/// 加速器格式，这里统一收敛到 `normalize_shortcut` 的友好形式，便于设置库
/// 持久化与字符串比较。
pub fn portal_trigger_to_accelerator(trigger: &str) -> Option<String> {
    let trimmed = trigger.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (modifiers, key) = if trimmed.contains('<') {
        // GTK 形式：`<Control><Alt>h`，修饰键各自包在尖括号里。
        let mut modifiers: Vec<String> = Vec::new();
        let mut rest = trimmed;
        while let Some(start) = rest.find('<') {
            let end = rest[start..].find('>')? + start;
            modifiers.push(rest[start + 1..end].to_string());
            rest = &rest[end + 1..];
        }
        (modifiers, rest.to_string())
    } else {
        // 规范形式：`CTRL+ALT+h`。
        let parts: Vec<&str> = trimmed
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let (key, modifiers) = parts.split_last()?;
        (
            modifiers.iter().map(|part| part.to_string()).collect(),
            key.to_string(),
        )
    };
    let order = ["Ctrl", "Alt", "Shift", "Super"];
    let mut friendly: Vec<&'static str> = Vec::new();
    for modifier in &modifiers {
        let name = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl",
            "alt" => "Alt",
            "shift" => "Shift",
            "super" | "meta" | "logo" | "win" => "Super",
            _ => return None,
        };
        if !friendly.contains(&name) {
            friendly.push(name);
        }
    }
    friendly.sort_by_key(|name| {
        order
            .iter()
            .position(|item| item == name)
            .unwrap_or(order.len())
    });
    let mut result = friendly.join("+");
    if !result.is_empty() {
        result.push('+');
    }
    result.push_str(&friendly_key_name(&key)?);
    Some(result)
}

/// 把单个主键名转成 xkbcommon keysym 名（用于发给 Portal）。
fn portal_keysym_name(key: &str) -> Option<String> {
    let lower = key.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "space" => "space",
        "return" | "enter" => "Return",
        "escape" | "esc" => "Escape",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "Page_Up",
        "pagedown" | "page_down" => "Page_Down",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        _ => {
            if key.chars().count() == 1 {
                return Some(key.to_ascii_lowercase());
            }
            if key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                return Some(key.to_string());
            }
            return None;
        }
    };
    Some(mapped.to_string())
}

/// 把单个主键名转成面向用户的友好名称（如 `space` → `Space`）。
fn friendly_key_name(key: &str) -> Option<String> {
    let lower = key.to_ascii_lowercase();
    match lower.as_str() {
        "space" => Some("Space".to_string()),
        "return" => Some("Return".to_string()),
        "escape" => Some("Escape".to_string()),
        "tab" => Some("Tab".to_string()),
        "backspace" => Some("Backspace".to_string()),
        "delete" => Some("Delete".to_string()),
        "page_up" => Some("PageUp".to_string()),
        "page_down" => Some("PageDown".to_string()),
        _ => {
            if key.chars().count() == 1 {
                Some(key.to_ascii_uppercase())
            } else if key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                Some(key.to_string())
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    #[test]
    fn accelerator_converts_to_portal_trigger() {
        assert_eq!(
            accelerator_to_portal_trigger("Alt+Space").as_deref(),
            Some("ALT+space")
        );
        assert_eq!(
            accelerator_to_portal_trigger("Ctrl+Shift+T").as_deref(),
            Some("CTRL+SHIFT+t")
        );
        assert_eq!(
            accelerator_to_portal_trigger("Super+Space").as_deref(),
            Some("LOGO+space")
        );
        assert_eq!(accelerator_to_portal_trigger("Alt"), None);
        assert_eq!(accelerator_to_portal_trigger(""), None);
    }

    #[test]
    fn portal_trigger_converts_to_accelerator() {
        assert_eq!(
            portal_trigger_to_accelerator("ALT+space").as_deref(),
            Some("Alt+Space")
        );
        assert_eq!(
            portal_trigger_to_accelerator("<Control><Alt>h").as_deref(),
            Some("Ctrl+Alt+H")
        );
        assert_eq!(
            portal_trigger_to_accelerator("<Alt>v").as_deref(),
            Some("Alt+V")
        );
        assert_eq!(portal_trigger_to_accelerator("").as_deref(), None);
    }

    #[test]
    fn portal_trigger_round_trips_through_accelerator() {
        let portal = accelerator_to_portal_trigger("Ctrl+Alt+Space").unwrap();
        assert_eq!(
            portal_trigger_to_accelerator(&portal).as_deref(),
            Some("Ctrl+Alt+Space")
        );
    }
}
