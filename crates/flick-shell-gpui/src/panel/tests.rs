//! 面板测试：事件归约、尺寸计算、Surface 判定与面板控件纯函数。
//!
//! 不 `use super::*`：父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进作用域，
//! 令内置 `#[test]` 解析到该宏并递归爆栈。

use crate::panel::state::AppState;

use crate::panel::DetachPayload;
use crate::theme;

pub(crate) fn state() -> AppState {
    AppState::new(flick_domain::theme::ThemeSnapshot::builtin(
        flick_domain::ThemeMode::Dark,
    ))
}

/// 托盘「主页」「设置」协议保持不变：`UiIntent::ShowHome` 仍带页签。
#[test]
fn tray_show_home_intent_is_unchanged_protocol() {
    let intent = flick_domain::UiIntent::ShowHome {
        tab: flick_domain::HomeTab::Preferences,
    };
    assert!(matches!(
        intent,
        flick_domain::UiIntent::ShowHome {
            tab: flick_domain::HomeTab::Preferences
        }
    ));
    assert!(!intent.is_action_invocation());
}

#[test]
fn detach_payload_carries_surface_identity() {
    let payload = DetachPayload {
        session_id: None,
        needs_search: false,
        search_placeholder: None,
        plugin_id: Some("demo".into()),
        surface_id: "page".into(),
        params: Default::default(),
        from_plugin_id: None,
        from_surface_id: None,
        geometry: None,
        footer: false,
    };
    assert_eq!(payload.surface_id, "page");
    assert_eq!(payload.plugin_id.as_deref(), Some("demo"));
}

#[test]
fn theme_tokens_expose_nav_and_accent() {
    let snapshot = flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark);
    let (ui, metrics) = theme::resolve(&snapshot);
    assert_eq!(ui.nav_selected, ui.surface);
    assert_eq!(
        ui.accent,
        flick_domain::theme::ThemeColor::rgb(53, 132, 228)
    );
    assert_eq!(metrics.radius_input, 13.0);
    assert_eq!(metrics.radius_button, 10.0);
}

/// 原生 Surface 缓存过期判定：会话关闭或切换即过期，无缓存不复位。
#[test]
fn native_slot_staleness_tracks_session_lifecycle() {
    use crate::panel::view::native_slot_is_stale;
    use flick_domain::SurfaceSessionId;

    let first = SurfaceSessionId::new();
    let second = SurfaceSessionId::new();

    // 会话关闭后必须过期（否则实体树泄漏）。
    assert!(native_slot_is_stale(Some(first), None));
    // 切换到别的会话必须过期。
    assert!(native_slot_is_stale(Some(first), Some(second)));
    // 同一会话保持缓存。
    assert!(!native_slot_is_stale(Some(first), Some(first)));
    // 本来就没有缓存时无需处理。
    assert!(!native_slot_is_stale(None, Some(first)));
    assert!(!native_slot_is_stale(None, None));
}
