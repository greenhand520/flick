//! 全局快捷键绑定：标识符、规范化与持久化模型。
//!
//! 快捷键绑定存的是**稳定目标**（[`InvocationTarget`]），而不是某个
//! `SearchResult.id` 快照；结果集变化后绑定依然有效。`label` 只是展示用快照，
//! 目标失效时由 UI 提示「目标已失效，请重新绑定」。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

use crate::error::ActionError;
use crate::invocation::InvocationTarget;

/// 快捷键绑定的唯一标识符（仅允许非空白值）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HotkeyBindingId(Arc<str>);

impl HotkeyBindingId {
    /// 校验并创建标识符。
    pub fn new(id: impl Into<String>) -> Result<Self, HotkeyError> {
        let raw: String = id.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(HotkeyError::EmptyId);
        }
        Ok(Self(Arc::from(trimmed)))
    }

    /// 不经验证创建（供内置/测试使用）。
    pub fn from_static(id: &'static str) -> Self {
        Self(Arc::from(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HotkeyBindingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 一条全局快捷键绑定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    /// 绑定标识符，持久化后不再变化。
    pub id: HotkeyBindingId,
    /// 归一化后的快捷键，例如 `Ctrl+Alt+D`。
    pub shortcut: String,
    /// 触发后要执行的目标（Action 或 Surface）。
    pub target: InvocationTarget,
    /// 展示用标签快照。
    pub label: String,
}

impl HotkeyBinding {
    /// 规范化快捷键后创建绑定。
    pub fn new(
        id: impl Into<String>,
        shortcut: &str,
        target: InvocationTarget,
        label: impl Into<String>,
    ) -> Result<Self, HotkeyError> {
        Ok(Self {
            id: HotkeyBindingId::new(id)?,
            shortcut: normalize_shortcut(shortcut)?,
            target,
            label: label.into(),
        })
    }
}

/// 快捷键相关错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    /// 绑定标识符为空。
    EmptyId,
    /// 快捷键字符串为空或缺少主键。
    EmptyShortcut,
    /// 修饰键重复，例如 `Ctrl+Ctrl+D`。
    DuplicateModifier(String),
    /// 无法识别的修饰键。
    UnknownModifier(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyId => f.write_str("hotkey binding id must not be blank"),
            Self::EmptyShortcut => f.write_str("shortcut must not be empty"),
            Self::DuplicateModifier(m) => write!(f, "duplicate modifier '{m}'"),
            Self::UnknownModifier(m) => write!(f, "unknown modifier '{m}'"),
        }
    }
}

impl std::error::Error for HotkeyError {}

impl From<HotkeyError> for ActionError {
    fn from(error: HotkeyError) -> Self {
        ActionError::InvalidInput {
            message: error.to_string(),
        }
    }
}

/// 归一化快捷键字符串。
///
/// 规则：以 `+` 分隔，修饰键大小写不敏感并统一为
/// `Ctrl`/`Alt`/`Shift`/`Super`，按固定顺序排列；主键保留并首字母大写
/// （单字符键转为大写，例如 `d` → `D`）。
pub fn normalize_shortcut(raw: &str) -> Result<String, HotkeyError> {
    let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
    if parts.is_empty() || parts.iter().any(|part| part.is_empty()) {
        return Err(HotkeyError::EmptyShortcut);
    }
    let (key, modifiers) = parts.split_last().expect("至少有一个主键");

    const ORDER: [&str; 4] = ["Ctrl", "Alt", "Shift", "Super"];
    let mut normalized: Vec<&'static str> = Vec::new();
    for modifier in modifiers {
        let canonical = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl",
            "alt" => "Alt",
            "shift" => "Shift",
            "super" | "meta" | "win" | "logo" => "Super",
            other => return Err(HotkeyError::UnknownModifier(other.to_string())),
        };
        if normalized.contains(&canonical) {
            return Err(HotkeyError::DuplicateModifier(canonical.to_string()));
        }
        normalized.push(canonical);
    }
    normalized.sort_by_key(|modifier| {
        ORDER
            .iter()
            .position(|candidate| candidate == modifier)
            .unwrap_or(ORDER.len())
    });

    let key = normalize_key(key)?;
    let mut result = normalized.join("+");
    if !result.is_empty() {
        result.push('+');
    }
    result.push_str(&key);
    Ok(result)
}

/// 归一化主键：单字符大写，多字符仅首字母大写。
fn normalize_key(key: &str) -> Result<String, HotkeyError> {
    if key.is_empty() {
        return Err(HotkeyError::EmptyShortcut);
    }
    let mut chars = key.chars();
    let first = chars.next().expect("非空").to_ascii_uppercase();
    Ok(format!("{first}{}", chars.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::ActionId;

    fn target() -> InvocationTarget {
        InvocationTarget::action(ActionId::from_static("flick.builtin.echo.v1.echo"))
    }

    #[test]
    fn binding_id_rejects_blank() {
        assert!(HotkeyBindingId::new("  ").is_err());
        assert_eq!(HotkeyBindingId::new(" dev-env ").unwrap().as_str(), "dev-env");
    }

    #[test]
    fn modifiers_are_canonicalized_and_ordered() {
        assert_eq!(normalize_shortcut("alt+ctrl+d").unwrap(), "Ctrl+Alt+D");
        assert_eq!(normalize_shortcut("shift + control + F1").unwrap(), "Ctrl+Shift+F1");
        assert_eq!(normalize_shortcut("super+space").unwrap(), "Super+Space");
    }

    #[test]
    fn shortcut_requires_a_key() {
        assert_eq!(normalize_shortcut(""), Err(HotkeyError::EmptyShortcut));
        assert_eq!(normalize_shortcut("Ctrl+"), Err(HotkeyError::EmptyShortcut));
    }

    #[test]
    fn duplicate_or_unknown_modifiers_are_rejected() {
        assert!(matches!(
            normalize_shortcut("Ctrl+Ctrl+D"),
            Err(HotkeyError::DuplicateModifier(_))
        ));
        assert!(matches!(
            normalize_shortcut("Hyper+D"),
            Err(HotkeyError::UnknownModifier(_))
        ));
    }

    #[test]
    fn binding_new_normalizes_shortcut() {
        let binding = HotkeyBinding::new("dev", "alt+ctrl+d", target(), "启动开发环境").unwrap();
        assert_eq!(binding.shortcut, "Ctrl+Alt+D");
        assert_eq!(binding.id.as_str(), "dev");
    }
}
