use super::*;

use flick_domain::*;
use std::time::{Duration, Instant};

use flick_search::project_route_item;

fn open_surface(session: SurfaceSessionId, needs_search: bool) -> SurfaceOpen {
    SurfaceOpen {
        surface_id: "surface".into(),
        session_id: session,
        needs_search,
        plugin_id: None,
        params: std::collections::BTreeMap::new(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        rendered_by_plugin: false,
        geometry: None,
        footer: false,
    }
}

fn state_in_surface_search(session: SurfaceSessionId) -> PanelState {
    let mut st = PanelState::new();
    st.visible = true;
    st.active_invocation = Some(InvocationId::new());
    st.surface_session = Some(session);
    st.surface_search = true;
    st.opened_surface = Some(open_surface(session, true));
    st
}

#[test]
fn surface_input_keeps_results_and_flush_is_noop() {
    let session = SurfaceSessionId::new();
    let mut st = state_in_surface_search(session);
    let before_active = st.active_invocation;

    let actions = st.update(PanelEvent::InputChanged("abc".into()));
    assert!(
        matches!(actions.as_slice(), [PanelAction::StartDebounce { .. }]),
        "surface input should start a debounce, got {actions:?}"
    );
    // 关键：Surface 搜索模式下输入变化绝不清空当前结果。
    assert!(
        st.opened_surface.is_some(),
        "surface input must not clear opened_surface"
    );
    assert_eq!(st.active_invocation, before_active);

    let revision = st.debounce_revision();
    let actions = st.update(PanelEvent::DebounceFlush { revision });
    // 原生 Surface 的搜索交互由外壳直接调用原生视图回调，presenter 不再转发。
    assert!(actions.is_empty(), "surface debounce flush should be a noop");
    assert!(st.surface_search());
}

#[test]
fn surface_hide_emits_surface_closed_and_clears_state() {
    let session = SurfaceSessionId::new();
    let mut st = state_in_surface_search(session);

    let actions = st.update(PanelEvent::Hide);
    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Surface(SurfaceEvent::Closed {
            session_id: session,
        })))
    );
    assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)));
    assert_eq!(st.surface_session(), None);
    assert!(!st.surface_search());
}

#[test]
fn surface_submitted_is_noop_for_native_search() {
    let session = SurfaceSessionId::new();
    let mut st = state_in_surface_search(session);
    st.query = "hello".into();

    let actions = st.update(PanelEvent::Submitted);
    // 原生 Surface 的搜索提交由外壳直接调用原生视图回调，presenter 不再转发。
    assert!(actions.is_empty(), "surface submitted should be a noop");
    assert!(st.surface_search());
}

/// Execution 项（provider 结果）按 Enter 走统一 `Invoke{entry}`，携带实例身份。
#[test]
fn submitted_execution_item_emits_unified_invoke() {
    let mut st = PanelState::new();
    st.visible = true;
    st.query = "fire".into();
    let parent = ActionId::from_static("flick.builtin.apps.launch");
    let item = ExecutionItem {
        item_id: "app:firefox".into(),
        parent_action_id: parent.clone(),
        invocation_id: InvocationId::new(),
        title: "Firefox".into(),
        subtitle: Some("firefox".into()),
        icon: None,
        badge: None,
        output: serde_json::to_value(
            ActionInput::plain_text("fire").with_fields(
                std::iter::once(("id".to_string(), "app:firefox".to_string())).collect(),
            ),
        )
        .unwrap(),
    };
    st.routes = vec![project_route_item(&RouteItem::execution(item, 0.0))];
    st.selection.set_total(1);

    let actions = st.update(PanelEvent::Submitted);
    let invocation_id = st.active_invocation.expect("active invocation set");
    match actions.as_slice() {
        [PanelAction::SendToHost(UiToHost::Invoke {
            generation,
            invocation_id: sent_invocation,
            entry,
            ..
        })] => {
            assert_eq!(*generation, Some(st.generation));
            assert_eq!(*sent_invocation, invocation_id);
            let Entry::Invocation(inv) = entry else {
                panic!("expected Invocation entry");
            };
            assert_eq!(inv.action_id, parent);
            assert_eq!(inv.item_id, "app:firefox");
            assert_eq!(inv.input.field("id"), Some("app:firefox"));
        }
        other => panic!("expected unified Invoke, got {other:?}"),
    }
}

#[test]
fn restore_surface_records_session_and_search() {
    let session = SurfaceSessionId::new();
    let mut st = PanelState::new();
    st.visible = true;
    st.active_invocation = Some(InvocationId::new());

    st.restore_surface(
        open_surface(session, true),
        String::new(),
        true,
        Instant::now(),
    );
    assert_eq!(st.surface_session(), Some(session));
    assert!(st.surface_search());
    assert!(st.active_invocation.is_none());
}

#[test]
fn surface_without_search_clears_query_and_routes() {
    let session = SurfaceSessionId::new();
    let mut st = PanelState::new();
    st.visible = true;
    st.query = "echo".into();
    st.pending_query = "echo".into();
    st.routes = vec![action_route("a.v1.one", "A", 1.0)];
    st.selection.set_total(1);
    let generation_before = st.generation;

    st.active_invocation = Some(InvocationId::new());
    st.restore_surface(
        open_surface(session, false),
        "echo".into(),
        false,
        Instant::now(),
    );

    assert_eq!(st.surface_session(), Some(session));
    assert!(
        !st.surface_search(),
        "needs_search=false 应标记为不显示搜索框"
    );
    assert!(st.query.is_empty(), "搜索框文本必须清空");
    assert!(st.pending_query.is_empty(), "待发查询必须清空");
    assert!(st.routes.is_empty(), "候选必须清空");
    assert_eq!(st.selection.total, 0, "选中态必须清空");
    assert_eq!(
        st.generation,
        generation_before.next(),
        "应推进代次作废旧查询"
    );
}

#[test]
fn captured_file_snapshot_keeps_attachments_and_queries_host() {
    let mut state = PanelState::new();
    state.visible = true;
    let file = flick_domain::FileInput {
        uri: "file:///tmp/a.txt".into(),
        display_name: "a.txt".into(),
        extension: Some("txt".into()),
        is_dir: false,
        mime: Some("text/plain".into()),
    };
    let snapshot = SearchInputSnapshot::files(vec![file.clone()], InputSource::DragDrop);

    let actions = state.update_at(PanelEvent::InputCaptured(snapshot.clone()), Instant::now());
    assert_eq!(state.input, snapshot);
    assert_eq!(state.query, "file:///tmp/a.txt");
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, PanelAction::StartDebounce { .. }))
    );

    let sent = state.update_at(
        PanelEvent::DebounceFlush {
            revision: state.debounce_revision(),
        },
        Instant::now(),
    );
    assert!(sent.iter().any(|a| matches!(
        a,
        PanelAction::SendToHost(UiToHost::QueryChanged { input, .. })
            if input.files == vec![file.clone()]
    )));
}

#[test]
fn manual_typing_updates_snapshot_text() {
    let mut state = PanelState::new();
    state.visible = true;
    state.update_at(PanelEvent::InputChanged("abc".into()), Instant::now());
    assert_eq!(state.input.kind, UiInputKind::Text);
    assert_eq!(state.input.text, "abc");
}

#[test]
fn manual_typing_clears_attachment_and_switches_to_manual() {
    let mut state = PanelState::new();
    state.visible = true;
    let file = flick_domain::FileInput {
        uri: "file:///tmp/a.txt".into(),
        display_name: "a.txt".into(),
        extension: Some("txt".into()),
        is_dir: false,
        mime: Some("text/plain".into()),
    };
    state.update_at(
        PanelEvent::InputCaptured(SearchInputSnapshot::files(
            vec![file],
            InputSource::ClipboardRecent,
        )),
        Instant::now(),
    );
    assert!(!state.input.files.is_empty());

    state.update_at(PanelEvent::InputChanged("abc".into()), Instant::now());
    assert_eq!(state.input.kind, UiInputKind::Text);
    assert_eq!(state.input.source, InputSource::Manual);
    assert!(state.input.files.is_empty());
    assert!(state.input.image.is_none());
}

/// 构造一个普通 Action 候选。
fn action_route(id: &'static str, title: &str, score: f64) -> SearchResult {
    project_route_item(&RouteItem::action(ActionId::from_static(id), title, score))
}

/// 构造一条带指定分组的结果行。
fn result_group(id: &'static str, kind: ResultGroupKind) -> SearchResult {
    let mut r = action_route(id, id, 1.0);
    r.group_kind = kind;
    r
}

/// 构造某父 Action 下的一条执行项。
fn execution_route(parent: &'static str, title: &str, score: f64) -> SearchResult {
    let item = ExecutionItem {
        item_id: format!("{parent}:{title}"),
        parent_action_id: ActionId::from_static(parent),
        invocation_id: InvocationId::new(),
        title: title.into(),
        subtitle: None,
        icon: None,
        badge: None,
        output: Default::default(),
    };
    project_route_item(&RouteItem::execution(item, score))
}

/// 让面板进入可见的手动输入状态。
fn visible_manual_panel() -> PanelState {
    let mut st = PanelState::new();
    st.update_at(
        PanelEvent::Show {
            activation_token: None,
        },
        Instant::now(),
    );
    st
}

#[test]
fn enter_defaults_to_first_keyword_group_item() {
    let mut st = visible_manual_panel();
    st.update_at(PanelEvent::InputChanged("x".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![
                result_group("t1", ResultGroupKind::InputType),
                result_group("k1", ResultGroupKind::Keyword),
                result_group("k2", ResultGroupKind::Keyword),
            ],
        },
        Instant::now(),
    );
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    assert!(
        matches!(actions.as_slice(), [PanelAction::SendToHost(UiToHost::Invoke { result_id, .. })] if result_id.ends_with("k1")),
        "未移动选中时回车应执行关键词组第一条，实际 {actions:?}"
    );
}

#[test]
fn enter_after_move_uses_selected_item() {
    let mut st = visible_manual_panel();
    st.update_at(PanelEvent::InputChanged("x".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![
                result_group("t1", ResultGroupKind::InputType),
                result_group("k1", ResultGroupKind::Keyword),
            ],
        },
        Instant::now(),
    );
    // 排序后 routes = [k1, t1]；初始选中 k1（关键词组第一条）。下移一次到 t1。
    st.update_at(PanelEvent::SelectionDown, Instant::now());
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    assert!(
        matches!(actions.as_slice(), [PanelAction::SendToHost(UiToHost::Invoke { result_id, .. })] if result_id.ends_with("t1")),
        "移动后回车应执行选中项，实际 {actions:?}"
    );
}

/// 构造一条「关键词命中行」：目标自带剥离后的 `text`，与当前输入不同。
fn keyword_engine_route(text: &str) -> SearchResult {
    let mut r = action_route("flick.builtin.web_search.search", "Google", 0.95);
    r.group_kind = ResultGroupKind::Keyword;
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("engine".to_string(), "google".to_string());
    r.entry = Entry::action_with_input(
        ActionId::from_static("flick.builtin.web_search.search"),
        ActionInput::plain_text(text).with_fields(fields),
    );
    r
}

/// Bug3：命中关键词的引擎行回车时，必须保留行自带的（已剥离关键词的）文本，
/// 不能用当前整条输入覆盖。否则 `gg` 会以 "gg" 直接开浏览器，而非进入补参。
#[test]
fn enter_keyword_row_keeps_row_text_not_current_input() {
    let mut st = visible_manual_panel();
    st.update_at(PanelEvent::InputChanged("gg".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![keyword_engine_route("")],
        },
        Instant::now(),
    );
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    match actions.as_slice() {
        [PanelAction::SendToHost(UiToHost::Invoke { entry, .. })] => {
            let Entry::Invocation(inv) = entry else {
                panic!("expected Invocation entry, got {entry:?}");
            };
            let input = &inv.input;
            assert_eq!(input.text, "", "关键词行应保留剥离后的空文本，而非覆盖成 gg");
            assert_eq!(
                input.fields.get("engine").map(String::as_str),
                Some("google"),
                "关键词行的引擎字段应保留"
            );
        }
        other => panic!("expected Invoke, got {other:?}"),
    }
}

/// 普通行（非关键词）回车仍用当前输入覆盖文本，保证 @/拖动等输入生效。
#[test]
fn enter_non_keyword_row_uses_current_input() {
    let mut st = visible_manual_panel();
    st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
    let mut row = action_route("demo.action", "Demo", 1.0);
    row.group_kind = ResultGroupKind::InputType;
    row.entry = Entry::action_with_input(
        ActionId::from_static("demo.action"),
        ActionInput::plain_text("旧快照"),
    );
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![row],
        },
        Instant::now(),
    );
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    match actions.as_slice() {
        [PanelAction::SendToHost(UiToHost::Invoke { entry, .. })] => {
            let Entry::Invocation(inv) = entry else {
                panic!("expected Invocation entry");
            };
            assert_eq!(inv.input.text, "rust", "普通行应使用当前输入文本");
        }
        other => panic!("expected Invoke, got {other:?}"),
    }
}

/// Bug2：没有关键词行时，回车执行「展示顺序第一条」。
/// routes 里混入网格来源行与普通行，排序后首条即用户看到的第一段第一条。
#[test]
fn enter_without_keyword_rows_executes_first_display_item() {
    let mut st = visible_manual_panel();
    st.update_at(PanelEvent::InputChanged("ip".into()), Instant::now());
    // 第一条来自 Grid 来源（如应用搜索里的 Document Viewer），分数较低。
    let mut provider_row = action_route("apps.open", "Document Viewer", 0.1);
    provider_row.group_kind = ResultGroupKind::InputType;
    provider_row.source = Some(flick_domain::SearchSource {
        provider_id: "apps".into(),
        title: "应用".into(),
        view: SearchResultView::Grid,
    });
    // 第二条是普通动作，分数更高——但因同属格段，保持原顺序（provider 在前）。
    let plain = result_group("sys.info", ResultGroupKind::InputType);
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![provider_row, plain],
        },
        Instant::now(),
    );
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    assert!(
        matches!(actions.as_slice(), [PanelAction::SendToHost(UiToHost::Invoke { result_id, .. })] if result_id == "action:apps.open"),
        "无关键词行时应执行展示顺序第一条（应用来源行），实际 {actions:?}"
    );
}

#[test]
fn enter_surface_records_session_and_restore_restores_previous_outcome() {
    let mut st = visible_manual_panel();
    let first = SurfaceSessionId::new();
    st.enter_surface(first, true);
    assert_eq!(st.surface_session(), Some(first));
    assert!(st.surface_search());

    let open = SurfaceOpen {
        surface_id: "detail".into(),
        session_id: first,
        needs_search: true,
        plugin_id: Some("demo".into()),
        params: Default::default(),
        from_plugin_id: None,
        from_surface_id: None,
        search_placeholder: None,
        rendered_by_plugin: false,
        geometry: None,
        footer: false,
    };
    st.restore_surface(open.clone(), "query".into(), true, Instant::now());
    assert_eq!(st.surface_session(), Some(first));
    assert_eq!(st.opened_surface, Some(open));
    assert_eq!(st.query, "query");
}

#[test]
fn surface_back_restores_previous_results_before_autoclear() {
    let mut st = visible_manual_panel();
    st.query = "abc".into();
    st.pending_query = "abc".into();
    st.input = SearchInputSnapshot::text("abc".to_string(), InputSource::Manual);
    st.routes = vec![action_route("demo.one", "One", 1.0)];
    st.selection.set_total(1);
    st.set_autoclear(Duration::from_secs(600));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);
    let session = SurfaceSessionId::new();

    st.restore_surface(
        open_surface(session, false),
        "abc".into(),
        false,
        Instant::now(),
    );
    assert!(st.routes.is_empty(), "进入插件页时搜索阶段结果应清空");

    let actions = st.update_at(PanelEvent::SurfaceBack, Instant::now());
    assert!(st.visible, "退出插件页不隐藏面板");
    assert_eq!(st.routes.len(), 1, "窗口期内应恢复进入前的结果");
    assert_eq!(st.query, "abc");
    assert!(actions.contains(&PanelAction::SendToHost(UiToHost::Surface(
        SurfaceEvent::Closed { session_id: session }
    ))));
    assert_eq!(st.surface_session(), None);
}

#[test]
fn surface_back_clears_after_autoclear_expired() {
    let mut st = visible_manual_panel();
    st.routes = vec![action_route("demo.one", "One", 1.0)];
    st.selection.set_total(1);
    st.set_autoclear(Duration::from_millis(1));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);
    let session = SurfaceSessionId::new();
    let entered = Instant::now();

    st.restore_surface(
        open_surface(session, false),
        String::new(),
        false,
        entered,
    );
    std::thread::sleep(Duration::from_millis(5));
    st.update_at(PanelEvent::SurfaceBack, Instant::now());

    assert!(st.routes.is_empty(), "超过 autoclear 窗口应保持清空");
    assert!(st.query.is_empty());
}

#[test]
fn surface_back_keeps_input_for_surface_with_search() {
    let session = SurfaceSessionId::new();
    let mut st = state_in_surface_search(session);
    st.query = "kept".into();
    st.set_autoclear(Duration::from_millis(1));
    let actions = st.update_at(PanelEvent::SurfaceBack, Instant::now());
    assert_eq!(st.query, "kept", "needs_search=true 的 Surface 退出保留输入");
    assert!(actions.contains(&PanelAction::SendToHost(UiToHost::Surface(
        SurfaceEvent::Closed { session_id: session }
    ))));
}

/// 构造一个「面板可见且有进行中调用」的状态。
fn panel_with_active_invocation() -> (PanelState, InvocationId) {
    let mut st = visible_manual_panel();
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);
    (st, invocation_id)
}

/// 输入变化使旧调用失效：先发 Cancel，再清空本地跟踪。
#[test]
fn input_change_cancels_active_invocation() {
    let (mut st, invocation_id) = panel_with_active_invocation();

    let actions = st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());

    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
        "expected Cancel, got {actions:?}"
    );
    assert_eq!(st.active_invocation, None);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, PanelAction::StartDebounce { .. })),
        "debounce must still start"
    );
}

/// 附件输入同样要取消旧调用。
#[test]
fn captured_input_cancels_active_invocation() {
    let (mut st, invocation_id) = panel_with_active_invocation();
    let file = FileInput {
        uri: "file:///tmp/a.txt".into(),
        display_name: "a.txt".into(),
        extension: Some("txt".into()),
        is_dir: false,
        mime: Some("text/plain".into()),
    };

    let actions = st.update_at(
        PanelEvent::InputCaptured(SearchInputSnapshot::files(vec![file], InputSource::DragDrop)),
        Instant::now(),
    );

    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
        "expected Cancel, got {actions:?}"
    );
    assert_eq!(st.active_invocation, None);
}

/// 隐藏面板时取消在途调用，同时照常上报关闭。
#[test]
fn hide_cancels_active_invocation() {
    let (mut st, invocation_id) = panel_with_active_invocation();

    let actions = st.update_at(PanelEvent::Hide, Instant::now());

    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
        "expected Cancel, got {actions:?}"
    );
    assert!(actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)));
    assert_eq!(st.active_invocation, None);
}

/// Esc 走同一条隐藏路径，也要取消。
#[test]
fn escape_cancels_active_invocation() {
    let (mut st, invocation_id) = panel_with_active_invocation();

    let actions = st.update_at(PanelEvent::EscapePressed, Instant::now());

    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
        "expected Cancel, got {actions:?}"
    );
    assert_eq!(st.active_invocation, None);
}

/// 面板重开视为新会话：上一会话的在途调用必须取消。
#[test]
fn reopen_cancels_active_invocation() {
    let (mut st, invocation_id) = panel_with_active_invocation();
    let now = Instant::now();
    st.update_at(PanelEvent::Hide, now);
    st.active_invocation = Some(invocation_id);

    let actions = st.update_at(
        PanelEvent::Show {
            activation_token: None,
        },
        now + Duration::from_secs(1),
    );

    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::Cancel { invocation_id })),
        "expected Cancel on reopen, got {actions:?}"
    );
    assert_eq!(st.active_invocation, None);
}

/// 没有进行中的调用时不得凭空发 Cancel。
#[test]
fn no_cancel_without_active_invocation() {
    let mut st = visible_manual_panel();

    for event in [
        PanelEvent::InputChanged("ho".into()),
        PanelEvent::EscapePressed,
    ] {
        let actions = st.update_at(event, Instant::now());
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, PanelAction::SendToHost(UiToHost::Cancel { .. }))),
            "unexpected Cancel: {actions:?}"
        );
    }
}

/// 展示列表应被 `search.result_limit` 截断。
#[test]
fn hidden_panel_keeps_input_within_autoclear_window() {
    let mut st = visible_manual_panel();
    st.set_autoclear(Duration::from_secs(60));
    let base = Instant::now();
    st.update_at(PanelEvent::InputChanged("hello".into()), base);
    st.update_at(PanelEvent::Hide, base);
    st.update_at(
        PanelEvent::Show { activation_token: None },
        base + Duration::from_secs(30),
    );
    assert_eq!(st.query, "hello");
}

#[test]
fn hidden_panel_resets_input_after_autoclear_window() {
    let mut st = visible_manual_panel();
    st.set_autoclear(Duration::from_secs(60));
    let base = Instant::now();
    st.update_at(PanelEvent::InputChanged("hello".into()), base);
    st.update_at(PanelEvent::Hide, base);
    st.update_at(
        PanelEvent::Show { activation_token: None },
        base + Duration::from_secs(90),
    );
    assert!(st.query.is_empty());
}

#[test]
fn zero_autoclear_never_resets() {
    let mut st = visible_manual_panel();
    st.set_autoclear(Duration::ZERO);
    let base = Instant::now();
    st.update_at(PanelEvent::InputChanged("hello".into()), base);
    st.update_at(PanelEvent::Hide, base);
    st.update_at(
        PanelEvent::Show { activation_token: None },
        base + Duration::from_secs(86_400),
    );
    assert_eq!(st.query, "hello");
}

#[test]
fn routes_are_truncated_to_result_limit() {
    let mut st = visible_manual_panel();
    st.set_result_limit(2);
    st.update_at(PanelEvent::InputChanged("ab".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: ["a.v1.i0", "a.v1.i1", "a.v1.i2", "a.v1.i3", "a.v1.i4"]
                .into_iter()
                .enumerate()
                .map(|(i, id)| action_route(id, &format!("Item{i}"), 5.0 - i as f64))
                .collect(),
        },
        Instant::now(),
    );
    assert_eq!(st.routes.len(), 2, "展示列表必须截断到上限");
    assert_eq!(st.selection.total, 2, "选中范围必须与展示列表一致");
    assert!(st.selection.selected(&st.routes).is_some());
}

/// 执行项并入后同样受上限约束，且不会留下孤儿子项。
#[test]
fn execution_results_respect_result_limit() {
    let mut st = visible_manual_panel();
    st.set_result_limit(2);
    st.update_at(PanelEvent::InputChanged("ap".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.apps", "Apps", 9.0)],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::ExecutionResults {
            generation: st.generation,
            items: vec![
                execution_route("a.v1.apps", "Firefox", 0.0),
                execution_route("a.v1.apps", "Files", 0.0),
            ],
        },
        Instant::now(),
    );
    assert_eq!(st.routes.len(), 2);
    assert_eq!(
        st.routes[0].entry.action_id(),
        Some(&ActionId::from_static("a.v1.apps")),
        "父项必须保留"
    );
}

/// `0` 视为 `1`，避免把结果区永久清空。
#[test]
fn zero_result_limit_is_clamped_to_one() {
    let mut st = PanelState::new();
    st.set_result_limit(0);
    assert_eq!(st.result_limit(), 1);
    st.set_result_limit(50);
    assert_eq!(st.result_limit(), 50);
}

/// 契约：动作返回 `NeedsInput` → 面板进入搜索模式（借搜索框补参，无需 Surface）。
#[test]
fn needs_input_enters_search_mode_with_label_and_prefill() {
    let mut st = visible_manual_panel();
    st.query = "goo".into();
    // 进入补参前，面板已有一批结果（图2：回车后这些结果应全部隐藏）。
    st.routes = vec![action_route("demo.one", "One", 1.0), action_route("demo.two", "Two", 0.5)];
    st.selection.set_total(2);
    // 模拟一次返回 NeedsInput 的调用（进入搜索模式）。
    let action_id = ActionId::from_static("flick.builtin.web_search.search");
    st.last_invoke_target = Some(InvocationTarget::action_with_input(
        action_id.clone(),
        ActionInput::plain_text("").with_fields({
            let mut f = std::collections::BTreeMap::new();
            f.insert("engine".to_string(), "google".to_string());
            f
        }),
    ));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);

    let actions = st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "query".into(),
                label: "Google".into(),
                placeholder: "在 Google 搜索…".into(),
                prefill: String::new(),
            },
            plugin_icon: None,
        },
        Instant::now(),
    );
    assert!(actions.is_empty(), "进入搜索模式本身不向下发调用");
    let sm = st.search_mode().expect("应进入搜索模式");
    assert_eq!(sm.label, "Google");
    assert_eq!(sm.field, "query");
    assert_eq!(sm.placeholder, "在 Google 搜索…");
    // 图2：进入补参后搜索框下方结果应全部隐藏。
    assert!(st.routes.is_empty(), "进入补参后应清空结果列表");
    assert_eq!(st.selection.total, 0, "进入补参后选中态应清零");
    // 引擎字段必须保留在补参目标上，否则重提时动作会再次索要引擎。
    match &sm.target {
        InvocationTarget::Action { input, .. } => {
            assert_eq!(input.field("engine"), Some("google"));
        }
        other => panic!("补参目标应保留引擎字段，实际 {other:?}"),
    }
}

/// 契约：搜索模式里补完输入按回车 → 用保留下来的 fields + 新文本重提。
#[test]
fn search_mode_submit_resubmits_with_retained_fields_and_new_text() {
    let mut st = visible_manual_panel();
    let action_id = ActionId::from_static("flick.builtin.web_search.search");
    st.last_invoke_target = Some(InvocationTarget::action_with_input(
        action_id.clone(),
        ActionInput::plain_text("").with_fields({
            let mut f = std::collections::BTreeMap::new();
            f.insert("engine".to_string(), "google".to_string());
            f
        }),
    ));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);
    st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "query".into(),
                label: "Google".into(),
                placeholder: "在 Google 搜索…".into(),
                prefill: String::new(),
            },
            plugin_icon: None,
        },
        Instant::now(),
    );

    // 用户在搜索框输入关键词。
    st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    match actions.as_slice() {
        [PanelAction::SendToHost(UiToHost::Invoke { entry, .. })] => {
            let Entry::Invocation(inv) = entry else {
                panic!("应为 Invocation 条目");
            };
            assert_eq!(&inv.action_id, &action_id);
            assert_eq!(inv.input.text, "rust", "新文本应带入");
            assert_eq!(inv.input.field("engine"), Some("google"), "引擎字段应保留");
        }
        other => panic!("补参提交应发 Invoke，实际 {other:?}"),
    }
}

/// 输入 `ho` 得到 A，再输入 `host` 得到 B：B 整批替换 A（不跨查询累积）。
#[test]
fn later_batch_replaces_previous_results() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        Instant::now(),
    );
    assert_eq!(st.routes.len(), 1);

    st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
    // 输入过程中保留旧行，避免结果区闪烁。
    assert_eq!(st.routes.len(), 1, "typing keeps previous rows until new batch");

    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.hosts", "Hosts", 2.0)],
        },
        Instant::now(),
    );
    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["Hosts"], "new batch must replace old rows");
    assert_eq!(st.selection.total, 1);
}

/// 同一 Action 在连续两批中出现时，后一批的分数直接覆盖前一批。
#[test]
fn later_batch_replaces_duplicate_rows() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        Instant::now(),
    );

    st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 2.0)],
        },
        Instant::now(),
    );

    assert_eq!(st.routes.len(), 1);
    assert_eq!(st.routes[0].score, 2.0);
}

/// Esc 清空查询与结果，然后仍然隐藏面板（照常发 SearchPanelClosed）。
#[test]
fn escape_clears_query_and_results() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        Instant::now(),
    );

    let actions = st.update_at(PanelEvent::EscapePressed, Instant::now());
    assert!(st.query.is_empty());
    assert!(st.routes.is_empty());
    assert_eq!(st.selection.total, 0);
    assert!(!st.visible);
    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)),
        "Esc must still report panel closed, got {actions:?}"
    );
}

/// 隐藏面板后重新显示：旧结果不会被带入新会话。
#[test]
fn hide_clears_results() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        Instant::now(),
    );

    st.update_at(PanelEvent::Hide, Instant::now());
    st.update_at(
        PanelEvent::Show {
            activation_token: None,
        },
        Instant::now(),
    );
    st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.hosts", "Hosts", 2.0)],
        },
        Instant::now(),
    );

    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["Hosts"],
        "hidden panel must drop old accumulation"
    );
}

/// 面板隐藏后（会话已结束、代次未推进），同代次的迟到 `Routes` 批次必须被丢弃。
#[test]
fn routes_after_hide_are_dropped() {
    let mut st = visible_manual_panel();
    let generation = st.generation;

    st.update_at(PanelEvent::Hide, Instant::now());
    // 隐藏不推进代次，模拟两阶段下 `Routes` 与隐藏交错到达。
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.late", "Late", 1.0)],
        },
        Instant::now(),
    );

    assert!(st.routes.is_empty(), "routes after hide must be dropped");
    assert_eq!(st.selection.total, 0);
}

/// 面板隐藏后（会话已结束、代次未推进），同代次的迟到 `ExecutionResults`
/// 必须被丢弃，不得把孤儿子项写回 `self.routes` 重新点亮结果区。
#[test]
fn execution_results_after_hide_are_dropped() {
    let mut st = visible_manual_panel();
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.one", "A", 1.0)],
        },
        Instant::now(),
    );

    st.update_at(PanelEvent::Hide, Instant::now());
    // 同代次执行项在隐藏后到达：应被丢弃而非写回。
    st.update_at(
        PanelEvent::ExecutionResults {
            generation,
            items: vec![execution_route("a.v1.one", "Orphan", 0.0)],
        },
        Instant::now(),
    );

    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert!(
        !titles.contains(&"Orphan"),
        "execution results after hide must be dropped, got {titles:?}"
    );
}

/// resume 窗口内快速重开：隐藏前同代次在途的执行项必须在重开后被判为
/// 陈旧丢弃，避免无父 Action 的孤儿执行项混入新会话。
#[test]
fn resume_within_window_invalidates_old_execution_results() {
    let mut st = visible_manual_panel();
    st.set_autoclear(Duration::from_secs(10));
    let now = Instant::now();
    let stale_gen = st.generation;

    // 隐藏前先造一个父 Action。
    st.update_at(
        PanelEvent::Routes {
            generation: stale_gen,
            items: vec![action_route("p.v1.parent", "父", 1.0)],
        },
        now,
    );
    assert_eq!(st.routes.len(), 1);

    st.update_at(PanelEvent::Hide, now);
    // 1s 后重开，仍在 10s 自动清空窗口内（不触发 reset_expired_session）。
    // 重开视为新会话：旧候选被清空，不再点亮结果区。
    let actions = st.update_at(
        PanelEvent::Show {
            activation_token: None,
        },
        now + Duration::from_secs(1),
    );
    assert!(
        st.routes.is_empty(),
        "reopened panel must clear previous candidates"
    );
    // visible_manual_panel() 的 query 为空，重开不应触发重新查询。
    assert!(
        actions.is_empty(),
        "empty query should not requery on reopen, got {actions:?}"
    );

    // 隐藏前同代次的在途执行项在重开后到达：应被判为陈旧丢弃。
    st.update_at(
        PanelEvent::ExecutionResults {
            generation: stale_gen,
            items: vec![execution_route("p.v1.parent", "child", 0.0)],
        },
        now + Duration::from_secs(1),
    );

    // 结果区仍为空：陈旧执行项不会点亮结果区。
    assert!(
        st.routes.is_empty(),
        "stale execution must not light up results in resumed session"
    );
}

/// resume 窗口内快速重开且输入非空：应清空旧候选并让宿主按当前输入重新查询。
#[test]
fn resume_within_window_requeries_and_clears_routes() {
    let mut st = visible_manual_panel();
    st.set_autoclear(Duration::from_secs(10));
    let now = Instant::now();

    st.update_at(PanelEvent::InputChanged("ho".into()), now);
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        now,
    );
    assert_eq!(st.routes.len(), 1);

    st.update_at(PanelEvent::Hide, now);
    // 1s 后重开（仍在 resume 窗口内）。
    let actions = st.update_at(
        PanelEvent::Show {
            activation_token: None,
        },
        now + Duration::from_secs(1),
    );

    // 重开推进代次并按当前输入（"ho"）重新查询。
    assert!(
        actions.iter().any(|action| matches!(
            action,
            PanelAction::SendToHost(UiToHost::QueryChanged { generation, .. })
                if *generation == st.generation
        )),
        "reopen with non-empty input must requery, got {actions:?}"
    );
    assert!(
        st.routes.is_empty(),
        "reopened panel must clear previous candidates"
    );
}

/// 附件输入（非手动）只替换，不累积。
#[test]
fn attachment_input_replaces_instead_of_accumulating() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.host", "Host", 1.0)],
        },
        Instant::now(),
    );

    let file = flick_domain::FileInput {
        uri: "file:///tmp/a.txt".into(),
        display_name: "a.txt".into(),
        extension: Some("txt".into()),
        is_dir: false,
        mime: Some("text/plain".into()),
    };
    st.update_at(
        PanelEvent::InputCaptured(SearchInputSnapshot::files(
            vec![file],
            InputSource::DragDrop,
        )),
        Instant::now(),
    );
    // 非手动输入必须立刻清掉旧结果。
    assert!(st.routes.is_empty());

    st.update_at(
        PanelEvent::Routes {
            generation: st.generation,
            items: vec![action_route("a.v1.file", "File Action", 1.0)],
        },
        Instant::now(),
    );
    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["File Action"]);
}

/// 旧代次的迟到批次必须被丢弃。
#[test]
fn late_old_generation_batch_is_dropped() {
    let mut st = visible_manual_panel();

    st.update_at(PanelEvent::InputChanged("ho".into()), Instant::now());
    let old_generation = st.generation;
    st.update_at(PanelEvent::InputChanged("host".into()), Instant::now());

    st.update_at(
        PanelEvent::Routes {
            generation: old_generation,
            items: vec![action_route("a.v1.stale", "Stale", 9.0)],
        },
        Instant::now(),
    );
    assert!(st.routes.is_empty());
}

/// 执行项插在父 Action 之后，其余候选顺序不变。
#[test]
fn execution_results_insert_after_parent_action() {
    let mut st = visible_manual_panel();
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![
                action_route("a.v1.one", "A", 1.0),
                action_route("b.v1.two", "B", 0.9),
            ],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::ExecutionResults {
            generation,
            items: vec![execution_route("a.v1.one", "A child", 0.0)],
        },
        Instant::now(),
    );
    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["A", "A child", "B"]);
    assert_eq!(st.selection.total, 3);
}

/// 代次不符的执行项直接丢弃。
#[test]
fn stale_execution_results_are_dropped() {
    let mut st = visible_manual_panel();
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.one", "A", 1.0)],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::ExecutionResults {
            generation: generation.next(),
            items: vec![execution_route("a.v1.one", "A child", 0.0)],
        },
        Instant::now(),
    );
    assert_eq!(st.routes.len(), 1);
    assert_eq!(st.routes[0].title, "A");
}

/// 同代次后续 `Routes` 批次整批替换（含此前的执行项），不跨批次保留。
#[test]
fn next_routes_batch_replaces_execution_items() {
    let mut st = visible_manual_panel();
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.one", "A", 1.0)],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::ExecutionResults {
            generation,
            items: vec![execution_route("a.v1.one", "A child", 0.0)],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("b.v1.two", "B", 0.5)],
        },
        Instant::now(),
    );
    let titles: Vec<&str> = st.routes.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["B"], "a later batch replaces the whole list");
}

/// 执行项合并后继承父项分数。
#[test]
fn execution_item_inherits_parent_score() {
    let mut st = visible_manual_panel();
    let generation = st.generation;
    st.update_at(
        PanelEvent::Routes {
            generation,
            items: vec![action_route("a.v1.one", "A", 0.8)],
        },
        Instant::now(),
    );
    st.update_at(
        PanelEvent::ExecutionResults {
            generation,
            items: vec![execution_route("a.v1.one", "A child", 0.0)],
        },
        Instant::now(),
    );
    assert_eq!(st.routes[1].score, 0.8);
}
/// 缺参动作应进入搜索模式：输入不触发全局查询，提交时用原目标补参。
#[test]
fn needs_input_enters_search_mode_and_submit_refills_target() {
    let mut st = visible_manual_panel();
    let action_id = ActionId::from_static("flick.builtin.web_search.v1.open");
    st.last_invoke_target = Some(InvocationTarget::action_with_input(
        action_id.clone(),
        ActionInput::plain_text(""),
    ));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);

    st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "query".into(),
                label: "网页搜索".into(),
                placeholder: "输入要搜索的内容…".into(),
                prefill: String::new(),
            },
            plugin_icon: None,
        },
        Instant::now(),
    );
    assert!(st.search_mode.is_some(), "NeedsInput 应进入搜索模式");

    // 搜索模式下输入变化只更新文本，不产生宿主动作。
    let actions = st.update_at(PanelEvent::InputChanged("rust".into()), Instant::now());
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, PanelAction::SendToHost(UiToHost::QueryChanged { .. }))),
        "搜索模式不应触发 QueryChanged"
    );

    let actions = st.update_at(PanelEvent::Submitted, Instant::now());
    let Some(PanelAction::SendToHost(UiToHost::Invoke { entry, .. })) =
        actions.into_iter().next()
    else {
        panic!("应发出 Invoke");
    };
    match entry {
        Entry::Invocation(inv) => {
            assert_eq!(inv.action_id, action_id);
            assert_eq!(inv.input.text, "rust");
        }
        other => panic!("条目应为 Invocation，实际 {other:?}"),
    }
}

/// 图1：进入补参搜索模式后，不应在搜索框下方留下「需要输入」那一行。
/// 即 `last_outcome` 必须清空（该行由它驱动渲染）。
#[test]
fn needs_input_search_mode_does_not_leave_hint_outcome() {
    let mut st = visible_manual_panel();
    let action_id = ActionId::from_static("flick.builtin.web_search.search");
    st.last_invoke_target = Some(InvocationTarget::action_with_input(
        action_id.clone(),
        ActionInput::plain_text(""),
    ));
    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);

    st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::NeedsInput {
                field: "query".into(),
                label: "Google".into(),
                placeholder: "在 Google 搜索…".into(),
                prefill: String::new(),
            },
            plugin_icon: None,
        },
        Instant::now(),
    );
    assert!(st.search_mode().is_some(), "应进入搜索模式");
    assert!(
        st.last_outcome.is_none(),
        "进入补参后不应保留 NeedsInput 结果，否则下方会渲染提示行"
    );
    assert!(st.routes.is_empty(), "进入补参后结果区应清空");
}

/// 图2：打开浏览器（Notice）执行完成后应隐藏面板，让位给前台应用。
#[test]
fn notice_completion_hides_panel_after_execution() {
    let (mut st, invocation_id) = panel_with_active_invocation();

    let actions = st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::Notice {
                message: "已在浏览器打开：https://www.google.com/search?q=rust".into(),
            },
            plugin_icon: None,
        },
        Instant::now(),
    );
    assert!(
        !st.visible,
        "Notice 执行完成后面板应隐藏，对齐 uTools 隐藏窗口"
    );
    assert!(
        actions.contains(&PanelAction::SendToHost(UiToHost::SearchPanelClosed)),
        "隐藏面板应上报 SearchPanelClosed，实际 {actions:?}"
    );
    assert!(
        st.last_outcome.is_none(),
        "Notice 不应残留在 last_outcome"
    );
}

/// 返回数据给面板展示的结果（Text）执行完成后，面板保持可见。
#[test]
fn text_completion_keeps_panel_visible() {
    let (mut st, invocation_id) = panel_with_active_invocation();

    let actions = st.update_at(
        PanelEvent::InvocationCompleted {
            invocation_id,
            outcome: ActionOutcome::Text("结果文本".into()),
            plugin_icon: None,
        },
        Instant::now(),
    );
    assert!(st.visible, "Text 结果应留在面板展示，不应隐藏");
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, PanelAction::SendToHost(UiToHost::SearchPanelClosed))),
        "不应上报关闭，实际 {actions:?}"
    );
    assert!(matches!(st.last_outcome, Some(ActionOutcome::Text(_))));
}

#[test]
fn progress_is_kept_only_while_an_invocation_is_in_flight() {
    let mut st = PanelState::new();
    let idle = st.progress.clone();
    st.update(PanelEvent::ActionProgress {
        stream: 7,
        update: ActionUpdate::text("没人要的旁白"),
    });
    assert_eq!(st.progress, idle, "没有进行中的调用时不收增量");

    let invocation_id = InvocationId::new();
    st.active_invocation = Some(invocation_id);
    st.update(PanelEvent::ActionProgress {
        stream: 7,
        update: ActionUpdate::text("正在翻页"),
    });
    assert_eq!(
        st.progress,
        Some(ActionUpdate::text("正在翻页")),
        "进行中就该把最近一块留下来给占位行用"
    );

    // 收尾时清掉：下一条调用不该看到上一条的旁白。
    st.update(PanelEvent::InvocationCompleted {
        invocation_id,
        outcome: ActionOutcome::Data(serde_json::Value::Null),
        plugin_icon: None,
    });
    assert_eq!(st.progress, None, "调用收尾后增量应当清空");
}
