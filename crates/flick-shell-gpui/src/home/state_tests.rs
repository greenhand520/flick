//! HomeWindowState 事件规则单测。
use std::time::{Duration, Instant};

use flick_domain::{ActionId, ActionInput, ActionOutcome, Entry, HomeSnapshot, HomeTab, UiToHost};

use super::page::HOME_REFRESH_THROTTLE_MS;
use super::state::{HomeEffect, HomeEvent, HomeWindowState};

fn sample_snapshot() -> HomeSnapshot {
    HomeSnapshot {
        plugins: Vec::new(),
        shortcuts: Vec::new(),
        actions: Vec::new(),
        settings: Vec::new(),
        recent: Vec::new(),
        paths: Vec::new(),
        plugin_failures: Vec::new(),
        themes: Vec::new(),
    }
}

#[test]
fn open_emits_home_request_and_selects_tab_page() {
    let mut state = HomeWindowState::new(HomeTab::Overview);
    let effects = state.update(HomeEvent::Open(HomeTab::Preferences), Instant::now());
    assert_eq!(state.page, HomeTab::Preferences);
    assert_eq!(
        effects,
        vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 1 })]
    );
}

#[test]
fn select_page_resets_scroll_without_protocol() {
    let mut state = HomeWindowState::new(HomeTab::Overview);
    state.scroll = 120.0;
    let effects = state.update(HomeEvent::SelectPage(HomeTab::Plugins), Instant::now());
    assert_eq!(state.page, HomeTab::Plugins);
    assert_eq!(state.scroll, 0.0);
    assert!(effects.is_empty());
}

#[test]
fn stale_snapshot_is_ignored() {
    let mut state = HomeWindowState::new(HomeTab::Overview);
    let _ = state.update(HomeEvent::Open(HomeTab::Overview), Instant::now());
    let effects = state.update(
        HomeEvent::Snapshot {
            request_id: 0,
            snapshot: sample_snapshot(),
        },
        Instant::now(),
    );
    assert!(effects.is_empty());
    assert!(state.snapshot.is_none());
}

#[test]
fn settings_changed_throttles_refresh_and_emits_request() {
    let mut state = HomeWindowState::new(HomeTab::Preferences);
    let now = Instant::now();
    let _ = state.update(HomeEvent::Open(HomeTab::Preferences), now);
    let first = state.update(
        HomeEvent::SettingsChanged {
            namespace: "core".into(),
        },
        now,
    );
    let second = state.update(
        HomeEvent::SettingsChanged {
            namespace: "core".into(),
        },
        now + Duration::from_millis(50),
    );
    let third = state.update(
        HomeEvent::SettingsChanged {
            namespace: "core".into(),
        },
        now + Duration::from_millis(HOME_REFRESH_THROTTLE_MS + 1),
    );
    assert_eq!(
        first,
        vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 2 })]
    );
    assert!(second.is_empty());
    assert_eq!(
        third,
        vec![HomeEffect::Send(UiToHost::HomeRequest { request_id: 3 })]
    );
}

#[test]
fn invoke_recent_item_restores_item_id_and_bound_input() {
    // 回归：最近使用里的 provider 结果重执行时，必须还原 item_id 与它绑定的
    // 输入（含 fields.id），否则 apps 会退化成「无输入」搜索分支返回空数组。
    let mut state = HomeWindowState::new(HomeTab::Actions);
    let action_id = ActionId::from_static("flick.builtin.apps.launch");
    let mut input = ActionInput::plain_text(String::new());
    input
        .fields
        .insert("id".to_string(), "firefox".to_string());
    let handle = serde_json::to_string(&input).unwrap();
    let effects = state.update(
        HomeEvent::InvokeAction {
            action_id: action_id.clone(),
            item_id: Some("firefox".to_string()),
            handle: Some(handle),
            title: Some("Firefox".to_string()),
        },
        Instant::now(),
    );
    match effects.as_slice() {
        [HomeEffect::Send(UiToHost::Invoke {
            entry: Entry::Invocation(inv),
            ..
        })] => {
            assert_eq!(inv.action_id, action_id);
            assert_eq!(inv.item_id, "firefox");
            assert_eq!(inv.input.field("id"), Some("firefox"));
            assert!(inv.display.is_some());
        }
        other => panic!("expected Invoke with restored entry, got {other:?}"),
    }
}

#[test]
fn invoke_action_tracks_invocation_and_needs_input_keeps_action_id() {
    let mut state = HomeWindowState::new(HomeTab::Actions);
    let action_id = ActionId::from_static("demo.action");
    let effects = state.update(
        HomeEvent::InvokeAction {
            action_id: action_id.clone(),
            item_id: None,
            handle: None,
            title: None,
        },
        Instant::now(),
    );
    let invocation_id = match effects.as_slice() {
        [HomeEffect::Send(UiToHost::Invoke { invocation_id, .. })] => *invocation_id,
        other => panic!("expected Invoke, got {other:?}"),
    };
    assert_eq!(state.active_invocation, Some(invocation_id));
    let _ = state.update(
        HomeEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "q".into(),
                label: "关键词".into(),
                placeholder: "输入".into(),
                prefill: "pre".into(),
            },
        },
        Instant::now(),
    );
    assert!(state.active_invocation.is_none());
    assert_eq!(
        state.pending_input.as_ref().map(|p| p.action_id.clone()),
        Some(action_id.clone())
    );
    let effects = state.update(
        HomeEvent::SubmitNeedsInput {
            text: "next".into(),
        },
        Instant::now(),
    );
    assert!(
        matches!(effects.as_slice(), [HomeEffect::Send(UiToHost::Invoke { entry: flick_domain::Entry::Invocation(inv), .. })] if &inv.action_id == &action_id && inv.input.text == "next")
    );
}

#[test]
fn needs_input_prompt_renders_label_and_submit_action() {
    let mut state = HomeWindowState::new(HomeTab::Actions);
    let action_id = ActionId::from_static("demo.action");
    let _ = state.update(
        HomeEvent::InvokeAction {
            action_id: action_id.clone(),
            item_id: None,
            handle: None,
            title: None,
        },
        Instant::now(),
    );
    let invocation_id = match &state.active_invocation {
        Some(id) => *id,
        None => panic!("expected active invocation"),
    };
    let _ = state.update(
        HomeEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "q".into(),
                label: "关键词".into(),
                placeholder: "输入关键词".into(),
                prefill: "pre".into(),
            },
        },
        Instant::now(),
    );
    let prompt = state.pending_input.as_ref().expect("pending input set");
    assert_eq!(prompt.label, "关键词");
    assert_eq!(prompt.placeholder, "输入关键词");
    assert_eq!(prompt.prefill, "pre");
    assert_eq!(prompt.action_id, action_id);
    // 提交后补参提示被消费，不允许残留。
    let _ = state.update(
        HomeEvent::SubmitNeedsInput { text: "x".into() },
        Instant::now(),
    );
    assert!(state.pending_input.is_none());
}
