//! ListShortcuts / BindShortcuts 结果映射与错误分类。

use ashpd::desktop::{ResponseError, global_shortcuts::Shortcut};
use flick_platform::shortcut::{
    ShortcutBinding, ShortcutError, portal_trigger_to_accelerator, toggle_search_shortcut_id,
};
use tracing::debug;

pub(super) fn shortcut_bindings(shortcuts: &[Shortcut]) -> Vec<ShortcutBinding> {
    shortcuts
        .iter()
        .map(|shortcut| ShortcutBinding {
            id: shortcut.id().to_owned(),
            description: shortcut.description().to_owned(),
            preferred_trigger: String::new(),
            actual_trigger: portal_trigger_to_accelerator(shortcut.trigger_description()).or_else(
                || {
                    let description = shortcut.trigger_description();
                    (!description.is_empty()).then(|| description.to_owned())
                },
            ),
        })
        .collect()
}

pub(super) fn session_handle(
    session: &ashpd::desktop::Session<ashpd::desktop::global_shortcuts::GlobalShortcuts>,
) -> Result<String, ShortcutError> {
    // ashpd 0.13.13 未公开 Session 对象路径的访问器。
    // 此变通方法依赖于该锁定版本的 `Serialize` 表示形式；
    // 每次升级 ashpd 时都应重新审视它，并优先采用将来公开的 path API。
    serde_json::to_value(session)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .ok_or_else(|| ShortcutError::SessionError {
            reason: "Portal CreateSession did not provide a usable session handle".into(),
        })
}

pub(super) fn unavailable_error(operation: &str, error: ashpd::Error) -> ShortcutError {
    debug!(
        operation,
        %error,
        error_category = "unavailable",
        "Portal client operation unavailable"
    );
    ShortcutError::Unavailable {
        reason: format!("Portal GlobalShortcuts is unavailable during {operation}: {error}"),
    }
}

pub(super) fn session_error<T>(
    operation: &str,
    result: Result<T, ashpd::Error>,
) -> Result<T, ShortcutError> {
    result.map_err(|error| {
        debug!(
            operation,
            %error,
            error_category = "session",
            "Portal session operation failed"
        );
        ShortcutError::SessionError {
            reason: format!("Portal {operation} failed: {error}"),
        }
    })
}

pub(super) fn session_zbus_error(operation: &str, _error: zbus::Error) -> ShortcutError {
    debug!(
        operation,
        error_category = "session",
        "Portal session listener operation failed"
    );
    ShortcutError::SessionError {
        reason: format!("Portal {operation} failed"),
    }
}

pub(super) fn validate_bind_response(
    bindings: Vec<ShortcutBinding>,
) -> Result<Vec<ShortcutBinding>, ShortcutError> {
    if bindings
        .iter()
        .any(|binding| binding.id == toggle_search_shortcut_id())
    {
        Ok(bindings)
    } else {
        Err(ShortcutError::RequestEnded {
            reason: format!(
                "BindShortcuts response did not include {}",
                toggle_search_shortcut_id()
            ),
        })
    }
}

pub(super) fn bind_error(error: ashpd::Error) -> ShortcutError {
    let normalized = classify_bind_error(&error);
    debug!(
        operation = "BindShortcuts",
        error_category = normalized.category(),
        "Portal shortcut binding failed"
    );
    normalized
}

pub(super) fn classify_bind_error(error: &ashpd::Error) -> ShortcutError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled)
        | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_)) => ShortcutError::UserCancelled,
        _ => ShortcutError::SessionError {
            reason: "Portal BindShortcuts failed".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_cancelled_response_is_user_cancelled() {
        assert!(matches!(
            classify_bind_error(&ashpd::Error::Response(ResponseError::Cancelled)),
            ShortcutError::UserCancelled
        ));
        assert!(matches!(
            classify_bind_error(&ashpd::Error::Portal(ashpd::PortalError::Cancelled(
                "cancelled".into(),
            ))),
            ShortcutError::UserCancelled
        ));
    }

    #[test]
    fn bind_other_response_is_a_session_failure() {
        assert!(matches!(
            classify_bind_error(&ashpd::Error::Response(ResponseError::Other)),
            ShortcutError::SessionError { ref reason } if reason == "Portal BindShortcuts failed"
        ));
    }

    #[test]
    fn bind_response_without_toggle_search_is_request_ended() {
        let expected = format!(
            "BindShortcuts response did not include {}",
            toggle_search_shortcut_id()
        );
        assert!(matches!(
            validate_bind_response(Vec::new()),
            Err(ShortcutError::RequestEnded { ref reason }) if reason == &expected
        ));
    }
}
