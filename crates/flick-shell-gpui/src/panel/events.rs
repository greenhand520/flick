//! 面板事件与效果：UI/宿主事件归约成面板事件，并给出视图层要执行的效果。
//!
//! 纯逻辑，不依赖 UI 框架，可直接单测。

use flick_domain::{HostToUi, SearchInputSnapshot, SurfaceContent, SurfaceSessionId, UiToHost};

/// 输入防抖窗口（毫秒）。仅决定何时发协议，不决定显示。
pub const DEBOUNCE_MILLIS: u64 = 150;

/// 进入 app 层的事件。
#[derive(Debug, Clone)]
pub enum UiEvent {
    InputChanged(String),
    /// UI 采集到完整输入快照（粘贴/拖拽/图片）。
    InputCaptured(SearchInputSnapshot),
    Submitted,
    EscapePressed,
    /// 退出当前 Surface 回到搜索框（面板保持可见）。
    SurfaceBack,
    /// 关闭整个插件 Surface（清空返回栈并关闭所有会话）。
    CloseSurface,
    SelectionUp,
    SelectionDown,
    DebounceElapsed {
        revision: u64,
    },
    Host(HostToUi),
    WindowClosed,
    ToggleTheme,
    DetachRequested,
    /// 点搜索框左图标：请求打开独立主页窗口。
    OpenHome,
}

/// 把一个自带会话的 Surface 分离为独立窗口所需的负载。
#[derive(Debug, Clone, PartialEq)]
pub struct DetachPayload {
    /// 来源 Surface 会话；缺失时只能打开无原生实现的快照窗口。
    pub session_id: Option<SurfaceSessionId>,
    pub content: SurfaceContent,
    pub needs_search: bool,
    /// Surface 声明的搜索框占位文字；None 表示使用默认「搜索」。
    pub search_placeholder: Option<String>,
    /// 提供原生实现的插件 id；None 表示只能渲染声明式内容。
    pub plugin_id: Option<String>,
    /// 原生 Surface id。
    pub surface_id: String,
    /// 原生 Surface 参数。
    pub params: std::collections::BTreeMap<String, String>,
    /// 来源 Surface 所属插件 id。
    pub from_plugin_id: Option<String>,
    /// 来源 Surface id。
    pub from_surface_id: Option<String>,
}

/// app 层要求视图层执行的效果。
#[derive(Debug, PartialEq)]
pub enum Effect {
    Send(UiToHost),
    StartDebounce {
        revision: u64,
    },
    Quit,
    Detach(DetachPayload),
    /// 请求打开（或激活）独立主页窗口并切到指定页签。
    OpenHome(flick_domain::HomeTab),
}

/// 一层 Surface 历史帧；返回时恢复该帧已打开的 Surface 与查询文本。
#[derive(Clone)]
pub struct SurfaceFrameInfo {
    /// 该帧的 Surface 会话。
    pub session_id: SurfaceSessionId,
    /// 该帧的 Surface id。
    pub surface_id: String,
    /// 该帧已打开的 Surface（含首帧内容）。
    pub open: flick_domain::SurfaceOpen,
    /// 该帧的查询文本。
    pub query: String,
    /// 该帧是否显示宿主搜索框。
    pub surface_search: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::panel::tests::{enter_surface_session, state, surface_with_text};
    use flick_domain::{ActionId, RouteItem, SURFACE_SCHEMA_VERSION, SurfaceNode};
    use std::time::{Duration, Instant};

    #[test]
    fn theme_and_result_limit_events_update_state() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ThemeChanged {
            theme: flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Light),
        }));
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Light);
        s.update(UiEvent::Host(HostToUi::ResultLimitChanged { limit: 3 }));
        assert_eq!(s.panel.result_limit(), 3);
    }

    #[test]
    fn toggle_theme_flips() {
        let mut s = state();
        s.update(UiEvent::ToggleTheme);
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Light);
        s.update(UiEvent::ToggleTheme);
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Dark);
    }

    #[test]
    fn escape_sends_search_panel_closed() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        let effects = s.update(UiEvent::EscapePressed);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::SearchPanelClosed)))
        );
    }

    #[test]
    fn obsolete_debounce_does_not_send_query() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        s.update(UiEvent::InputChanged("ec".into()));
        let obsolete = s.panel.debounce_revision();
        s.update(UiEvent::InputChanged("echo".into()));

        let a = s.update(UiEvent::DebounceElapsed { revision: obsolete });
        assert!(
            !a.iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::QueryChanged { .. })))
        );

        let current = s.panel.debounce_revision();
        let b = s.update(UiEvent::DebounceElapsed { revision: current });
        assert!(b.iter().any(|e| matches!(
            e,
            Effect::Send(UiToHost::QueryChanged { input, .. }) if input.text == "echo"
        )));
    }

    /// 点搜索框左图标只发「打开主页窗口」效果，不再改面板状态。
    #[test]
    fn home_icon_emits_open_home_effect() {
        let mut s = state();
        s.panel.visible = true;
        s.panel.query = "git".into();
        let effects = s.update(UiEvent::OpenHome);
        assert!(matches!(
            effects.as_slice(),
            [Effect::OpenHome(flick_domain::HomeTab::Overview)]
        ));
        // 查询不被清空：主页是独立窗口，不碰搜索面板状态。
        assert_eq!(s.panel.query, "git");
    }

    #[test]
    fn detach_effect_only_with_surface() {
        let mut s = state();
        // 无 Surface：不产出 Detach。
        let none = s.update(UiEvent::DetachRequested);
        assert!(!none.iter().any(|e| matches!(e, Effect::Detach(_))));

        // 有 Surface：产出一个 Detach，内容与会话一致。
        let content = SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: Some("系统信息".into()),
            body: vec![SurfaceNode::Heading {
                id: None,
                text: "系统信息".into(),
            }],
        };
        let session_id = SurfaceSessionId::new();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id,
                content: content.clone(),
                needs_search: true,
                search_placeholder: Some("搜索插件…".into()),
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
            },
            String::new(),
            true,
            Instant::now(),
        );
        let effects = s.update(UiEvent::DetachRequested);
        let payload = effects
            .iter()
            .find_map(|e| match e {
                Effect::Detach(p) => Some(p),
                _ => None,
            })
            .expect("should produce Effect::Detach");
        assert_eq!(payload.content, content);
        assert_eq!(payload.session_id, Some(session_id));
        assert!(payload.needs_search);
        assert_eq!(payload.search_placeholder.as_deref(), Some("搜索插件…"));
    }



    #[test]
    fn surface_failed_sets_error_and_input_clears_it() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);

        let effects = s.update(UiEvent::Host(HostToUi::SurfaceFailed {
            session_id: session,
            message: "boom".into(),
        }));
        assert!(effects.is_empty());
        assert_eq!(s.surface_error(), Some("boom"));

        s.update(UiEvent::InputChanged("next".into()));
        assert_eq!(s.surface_error(), None);
    }

    #[test]
    fn surface_failed_other_session_is_ignored() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);

        s.update(UiEvent::Host(HostToUi::SurfaceFailed {
            session_id: SurfaceSessionId::new(),
            message: "ignored".into(),
        }));
        assert_eq!(s.surface_error(), None);
    }

    #[test]
    fn captured_snapshot_dispatches_input_captured_event() {
        use flick_domain::{FileInput, InputSource};

        let mut s = state();
        let file = FileInput {
            uri: "file:///tmp/a.png".into(),
            display_name: "a.png".into(),
            extension: Some("png".into()),
            is_dir: false,
            mime: Some("image/png".into()),
        };
        let snapshot = SearchInputSnapshot::files(vec![file], InputSource::Paste);
        let effects = s.update(UiEvent::InputCaptured(snapshot.clone()));

        assert_eq!(s.panel.input, snapshot);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::StartDebounce { .. }))
        );
    }

    /// 最近使用事件整体替换 chip 行数据，且不产生副作用。
    #[test]
    fn recent_used_event_replaces_chip_row() {
        let mut s = state();
        assert!(s.recent.is_empty());
        let first = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.plugin.a"),
            title: "示例 A".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1_700_000_000,
        }];
        let effects = s.update(UiEvent::Host(HostToUi::RecentUsed { items: first }));
        assert!(effects.is_empty());
        assert_eq!(s.recent.len(), 1);
        // 第二次推送整体替换，不做追加。
        let second = vec![
            flick_domain::RecentEntry {
                action_id: ActionId::from_static("demo.plugin.b"),
                title: "示例 B".into(),
                plugin_id: "demo.plugin".into(),
                plugin_name: "Demo".into(),
                plugin_icon: None,
                used_at_secs: 1_700_000_100,
            },
            flick_domain::RecentEntry {
                action_id: ActionId::from_static("demo.plugin.c"),
                title: "示例 C".into(),
                plugin_id: "demo.plugin".into(),
                plugin_name: "Demo".into(),
                plugin_icon: None,
                used_at_secs: 1_700_000_050,
            },
        ];
        s.update(UiEvent::Host(HostToUi::RecentUsed { items: second }));
        assert_eq!(s.recent.len(), 2);
        assert_eq!(s.recent[0].action_id.as_str(), "demo.plugin.b");
    }

    /// 开关与自动粘贴窗口事件只改状态，不产生副作用。
    #[test]
    fn shell_config_events_update_state() {
        let mut s = state();
        let effects = s.update(UiEvent::Host(HostToUi::ShowRecentChanged {
            enabled: false,
        }));
        assert!(effects.is_empty());
        assert!(!s.show_recent);
        s.update(UiEvent::Host(HostToUi::AutoPasteChanged {
            window: Duration::ZERO,
        }));
        assert!(s.auto_paste.is_zero());
        s.update(UiEvent::Host(HostToUi::AutoClearChanged {
            window: Duration::from_secs(30),
        }));
        assert_eq!(s.panel.autoclear(), Duration::from_secs(30));
    }
}
