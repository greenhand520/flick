//! 全局快捷键绑定：标识符、规范化与持久化模型。
//!
//! 快捷键绑定存的是**稳定目标**（[`InvocationTarget`]），而不是某个
//! `SearchResult.id` 快照；结果集变化后绑定依然有效。`label` 只是展示用快照，
//! 目标失效时由 UI 提示「目标已失效，请重新绑定」。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

use flick_plugin::error::ActionError;
use flick_plugin::invocation::InvocationTarget;
use flick_plugin::settings::{HotkeyError, normalize_shortcut};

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

/// 把快捷键错误转成动作错误。
///
/// 不能写成 `impl From<HotkeyError> for ActionError`：两者现在分属不同 crate，
/// 孤儿规则不允许。调用方改用本函数。
pub fn hotkey_action_error(error: HotkeyError) -> ActionError {
    ActionError::InvalidInput {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_plugin::id::ActionId;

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
