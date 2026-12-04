//! 面板测试：事件归约、尺寸计算、Surface 判定与面板控件纯函数。
//!
//! 不 `use super::*`：父模块的 `use gpui_kit::*` 会把 gpui 的 `test` 宏带进作用域，
//! 令内置 `#[test]` 解析到该宏并递归爆栈。

use crate::panel::state::AppState;
use flick_domain::{
    ActionId, HostToUi, RouteItem, SURFACE_SCHEMA_VERSION, SurfaceContent, SurfaceNode,
    SurfaceSessionId, UiToHost,
};
use std::time::Instant;

use crate::panel::DetachPayload;
use crate::{Effect, UiEvent, theme};

pub(crate) fn state() -> AppState {
    AppState::new(flick_domain::theme::ThemeSnapshot::builtin(
        flick_domain::ThemeMode::Dark,
    ))
}

pub(crate) fn test_surface(title: &str) -> SurfaceContent {
    SurfaceContent {
        schema_version: SURFACE_SCHEMA_VERSION,
        title: Some(title.into()),
        body: Vec::new(),
    }
}

/// 通过发 Invoke + InvocationCompleted 建立面板 Surface 会话。
pub(crate) fn enter_surface_session(
    s: &mut AppState,
    session: SurfaceSessionId,
    needs_search: bool,
) {
    s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
        activation_token: None,
    }));
    s.panel.query = "clipboard".into();
    s.panel.routes = vec![flick_search::project_route_item(&RouteItem::action(
        ActionId::new("demo.builtin.clipboard.show").unwrap(),
        "剪贴板",
        1.0,
    ))];
    s.panel.selection.set_total(1);
    let effects = s.update(UiEvent::Submitted);
    let invocation_id = effects
        .iter()
        .find_map(|e| match e {
            Effect::Send(UiToHost::Invoke { invocation_id, .. }) => Some(*invocation_id),
            _ => None,
        })
        .expect("submit should invoke");
    let _ = invocation_id;
    s.panel.restore_surface(
        flick_domain::SurfaceOpen {
            surface_id: "clipboard".into(),
            session_id: session,
            content: surface_with_text("old"),
            needs_search,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
        },
        String::new(),
        needs_search,
        Instant::now(),
    );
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
        content: SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: None,
            body: Vec::new(),
        },
        needs_search: false,
        search_placeholder: None,
        plugin_id: Some("demo".into()),
        surface_id: "page".into(),
        params: Default::default(),
        from_plugin_id: None,
        from_surface_id: None,
    };
    assert_eq!(payload.surface_id, "page");
    assert_eq!(payload.plugin_id.as_deref(), Some("demo"));
}

pub(crate) fn surface_with_text(text: &str) -> SurfaceContent {
    SurfaceContent {
        schema_version: SURFACE_SCHEMA_VERSION,
        title: Some("剪贴板".into()),
        body: vec![SurfaceNode::Text {
            id: None,
            text: text.into(),
            muted: false,
        }],
    }
}

/// 整数设置项只在范围内才提交，越界与非法文本都丢弃。

/// 步进控件在边界处停下，0 仍是合法值（「关闭」语义）。

/// 快捷键捕获必须带修饰键，且归一化成 `Alt+Space` 这类规范形式。

/// 手工输入的快捷键文本同样要求修饰键。

/// Json 设置项要求能解析，纯文本不提交。

/// Bool / Enum 由专用控件处理，文本通道一律返回 None。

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
