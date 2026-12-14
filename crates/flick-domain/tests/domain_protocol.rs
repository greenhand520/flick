//! 领域协议测试：验证核心类型按设计工作。

use flick_domain::*;

// ─── UiIntent 从不是动作调用 ──────────────────────────────────

#[test]
fn portal_intent_is_not_an_action_request() {
    let intent = UiIntent::ShowSearchPanel {
        activation_token: None,
    };
    assert!(!intent.is_action_invocation());
}

#[test]
fn hide_intent_is_not_an_action_request() {
    let intent = UiIntent::HideSearchPanel;
    assert!(!intent.is_action_invocation());
}

// ─── ActionRequest 构造 ──────────────────────────────────────────────

#[test]
fn action_request_defaults_to_ui_source_and_unique_invocation() {
    let request = ActionRequest::new_echo("hello");
    assert_eq!(request.source, flick_domain::ActionSource::Ui);
    assert_ne!(request.invocation_id, InvocationId::new());
}

#[test]
fn echo_request_has_correct_action_id() {
    let request = ActionRequest::new_echo("test");
    assert_eq!(request.action_id.as_str(), "flick.builtin.echo.v1.echo");
}

#[test]
fn invocation_source_covers_system_event_and_mcp() {
    // 来源枚举已合并：快捷键、系统事件、MCP 都是独立变体。
    let sources = [
        flick_domain::InvocationSource::Hotkey,
        flick_domain::InvocationSource::SystemEvent,
        flick_domain::InvocationSource::Mcp,
    ];
    assert_eq!(sources.len(), 3);
}

// ─── 标识符验证 ───────────────────────────────────────────────────────────

#[test]
fn action_id_rejects_blank_values() {
    assert!(ActionId::new("").is_err());
    assert!(ActionId::new("   ").is_err());
    assert!(ActionId::new("\t\n").is_err());
}

#[test]
fn action_id_accepts_valid_values() {
    assert!(ActionId::new("flick.builtin.echo.v1.echo").is_ok());
    assert!(ActionId::new("  trimmed  ").is_ok());
}

// ─── QueryGeneration ─────────────────────────────────────────────────────────

#[test]
fn query_generation_is_monotonically_increasing() {
    let g1 = QueryGeneration::INITIAL;
    let g2 = g1.next();
    let g3 = g2.next();
    assert!(g1 < g2);
    assert!(g2 < g3);
}

#[test]
fn query_generation_default_is_initial() {
    let g = QueryGeneration::default();
    assert_eq!(g, QueryGeneration::INITIAL);
    assert_eq!(g.value(), 1);
}

// ─── JSON 序列化 ──────────────────────────────────────────────────────

#[test]
fn action_outcome_data_serializes_stably() {
    let outcome = ActionOutcome::Data(serde_json::json!({"echo": "hello"}));
    let json = serde_json::to_string(&outcome).unwrap();
    assert!(json.contains("echo"));
    assert!(json.contains("hello"));
    let back: ActionOutcome = serde_json::from_str(&json).unwrap();
    assert_eq!(outcome, back);
}

#[test]
fn action_error_serializes_with_code() {
    let err = ActionError::UnknownAction {
        action_id: "test".into(),
    };
    assert_eq!(err.code(), "UNKNOWN_ACTION");

    let json = serde_json::to_string(&err).unwrap();
    let back: ActionError = serde_json::from_str(&json).unwrap();
    assert_eq!(back.code(), "UNKNOWN_ACTION");
}

#[test]
fn busy_error_has_stable_code_and_message() {
    let err = ActionError::Busy {
        action_id: "flick.builtin.ocr.v1.ocr".into(),
    };
    assert_eq!(err.code(), "BUSY");
    assert_eq!(err.user_message(), "This action is already running.");

    // 用户安全信息不暴露内部 action id。
    assert!(!err.user_message().contains("flick.builtin.ocr"));

    let json = serde_json::to_string(&err).unwrap();
    let back: ActionError = serde_json::from_str(&json).unwrap();
    assert_eq!(back, err);
}

#[test]
fn ui_to_host_round_trips() {
    let messages = vec![
        UiToHost::QueryChanged {
            generation: QueryGeneration::INITIAL,
            input: SearchInputSnapshot::text("hello", InputSource::Manual),
        },
        UiToHost::SearchPanelClosed,
        UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "action:flick.builtin.echo.v1.echo".into(),
            invocation_id: InvocationId::new(),
            entry: flick_domain::Entry::action_with_input(
                ActionId::from_static("flick.builtin.echo.v1.echo"),
                ActionInput::plain_text("hello"),
            ),
        },
        UiToHost::Surface(SurfaceEvent::Navigate {
            from_session_id: SurfaceSessionId::new(),
            plugin_id: "demo.plugin".into(),
            surface_id: "detail".into(),
            params: [("id".to_string(), "42".to_string())].into_iter().collect(),
        }),
        UiToHost::Surface(SurfaceEvent::Back {
            from_session_id: SurfaceSessionId::new(),
        }),
        UiToHost::Cancel {
            invocation_id: InvocationId::new(),
        },
        UiToHost::Invoke {
            generation: Some(QueryGeneration::INITIAL),
            result_id: "app:firefox".into(),
            invocation_id: InvocationId::new(),
            entry: flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
                action_id: ActionId::from_static("test.apps.search"),
                item_id: "app:firefox".into(),
                input: flick_domain::ActionInput::none(),
                display: Some(flick_domain::EntryDisplay {
                    title: "Firefox".into(),
                    subtitle: Some("firefox".into()),
                    icon: None,
                    badge: None,
                    plugin_id: Some("test.apps".into()),
                    plugin_name: Some("应用".into()),
                }),
            }),
        },
        UiToHost::HomeRequest { request_id: 7 },
        UiToHost::Invoke {
            generation: None,
            result_id: String::new(),
            invocation_id: InvocationId::new(),
            entry: flick_domain::Entry::Invocation(flick_domain::EntryInvocation {
                action_id: ActionId::from_static("flick.builtin.web_search.search"),
                item_id: "engine:google".to_string(),
                input: flick_domain::ActionInput::none(),
                display: None,
            }),
        },
        UiToHost::SetSetting {
            key: flick_domain::SettingKey::new(
                flick_domain::SettingNamespace::Core,
                "search.result_limit",
            ),
            value: flick_domain::SettingValue::Integer(20),
        },
        UiToHost::ResetSetting {
            key: flick_domain::SettingKey::new(
                flick_domain::SettingNamespace::Core,
                "theme.mode",
            ),
        },
        UiToHost::SuspendShortcuts { suspended: true },
        UiToHost::SuspendShortcuts { suspended: false },
        UiToHost::ImportTheme {
            path: "/tmp/x.flick_theme".into(),
        },
        UiToHost::Surface(SurfaceEvent::Notice {
            message: "已复制".into(),
        }),
    ];
    for msg in messages {
        let json = serde_json::to_string(&msg).unwrap();
        let back: UiToHost = serde_json::from_str(&json).unwrap();
        assert_eq!(back, msg);
    }
}

/// 托盘「设置」用 `ShowHome` 指定页签；该意图同样不是动作调用。
#[test]
fn show_home_intent_is_not_an_action_request() {
    let intent = UiIntent::ShowHome {
        tab: flick_domain::HomeTab::Preferences,
    };
    assert!(!intent.is_action_invocation());
    let json = serde_json::to_string(&intent).unwrap();
    let back: UiIntent = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        back,
        UiIntent::ShowHome {
            tab: flick_domain::HomeTab::Preferences
        }
    ));
}

/// 旧宿主发来的 `SurfaceOpened` 帧里没有 `footer` 键：新外壳必须照常解析，
/// 并按「未声明 = 不显示底栏」处理。
#[test]
fn surface_opened_without_footer_defaults_to_false() {
    let legacy = serde_json::json!({
        "SurfaceOpened": {
            "from_session_id": null,
            "surface_id": "detail",
            "open": {
                "surface_id": "detail",
                "session_id": SurfaceSessionId::new(),
                "needs_search": true,
                "plugin_id": "demo.plugin",
                "params": {},
                "from_plugin_id": null,
                "from_surface_id": null,
                "search_placeholder": null,
                "geometry": null
            }
        }
    });
    let parsed: HostToUi = serde_json::from_value(legacy).expect("缺 footer 键也应能解析");
    let HostToUi::SurfaceOpened { open, .. } = parsed else {
        panic!("应解析为 SurfaceOpened");
    };
    assert!(!open.footer, "缺省时必须不显示底栏");
    assert!(open.needs_search, "其余字段不受影响");

    // 显式 true 往返后仍是 true。
    let mut value = serde_json::to_value(HostToUi::SurfaceOpened {
        from_session_id: None,
        surface_id: "detail".into(),
        open: flick_domain::SurfaceOpen {
            footer: true,
            rendered_by_plugin: false,
            needs_search: true,
            ..open
        },
    })
    .expect("序列化");
    let reparsed: HostToUi = serde_json::from_value(value.clone()).expect("反序列化");
    let HostToUi::SurfaceOpened { open, .. } = reparsed else {
        panic!("应解析为 SurfaceOpened");
    };
    assert!(open.footer);
    assert!(open.needs_search);
    value["SurfaceOpened"]["open"]
        .as_object_mut()
        .expect("open 是对象")
        .remove("footer");
    let legacy: HostToUi = serde_json::from_value(value).expect("去掉 footer 后仍可解析");
    let HostToUi::SurfaceOpened { open, .. } = legacy else {
        panic!("应解析为 SurfaceOpened");
    };
    assert!(!open.footer);
}

#[test]
fn host_to_ui_round_trips() {
    let messages = vec![
        HostToUi::ShowSearchPanel {
            activation_token: Some("token123".into()),
        },
        HostToUi::ShowHome {
            tab: flick_domain::HomeTab::Preferences,
        },
        HostToUi::HideSearchPanel,
        HostToUi::Shutdown,
        HostToUi::RuntimeStatus(RuntimeStatus::Running),
        HostToUi::SurfaceOpened {
            from_session_id: Some(SurfaceSessionId::new()),
            surface_id: "detail".into(),
            open: flick_domain::SurfaceOpen {
                surface_id: "detail".into(),
                session_id: SurfaceSessionId::new(),
                needs_search: false,
                plugin_id: Some("demo.plugin".into()),
                params: [("id".to_string(), "42".to_string())].into_iter().collect(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: Some("搜索文件…".into()),
                rendered_by_plugin: false,
                geometry: None,
                footer: false,
            },
        },
        HostToUi::SurfaceBackRequested {
            from_session_id: SurfaceSessionId::new(),
        },
        HostToUi::HomeSnapshot {
            request_id: 3,
            snapshot: flick_domain::HomeSnapshot {
                plugin_failures: vec![flick_domain::PluginRegistrationFailure {
                    plugin_id: "demo.plugin".into(),
                    name: "Demo".into(),
                    summary: "动作 id 不能与插件 id 相同".into(),
                }],
                ..flick_domain::HomeSnapshot::default()
            },
        },
        HostToUi::HomeSnapshotFailed {
            request_id: 4,
            message: "boom".into(),
        },
        HostToUi::SettingsChanged {
            namespace: "core".into(),
        },
        HostToUi::ShowRecentChanged { enabled: false },
        HostToUi::AutoPasteChanged {
            window: std::time::Duration::from_secs(6),
        },
        HostToUi::AutoClearChanged {
            window: std::time::Duration::from_secs(60),
        },
        HostToUi::ThemeChanged {
            theme: flick_domain::ThemeSnapshot::builtin(flick_domain::ThemeMode::Light),
        },
        HostToUi::ThemeImportResult {
            ok: true,
            message: "imported".into(),
            theme_id: Some("x".into()),
        },
        HostToUi::WindowControlsChanged {
            style: flick_domain::WindowControlStyle::Adwaita,
        },
        HostToUi::RecentUsed {
            items: vec![flick_domain::RecentEntry {
                action_id: flick_domain::ActionId::from_static("demo.a"),
                title: "示例".into(),
                plugin_id: "demo.plugin".into(),
                plugin_name: "Demo".into(),
                plugin_icon: None,
                item_id: None,
                handle: None,
                used_at_secs: 1_700_000_000,
            }],
        },
    ];
    for msg in messages {
        let json = serde_json::to_string(&msg).unwrap();
        let back: HostToUi = serde_json::from_str(&json).unwrap();
        assert_eq!(back, msg);
    }
}

#[test]
fn execution_results_event_carries_generation_and_items() {
    let message = HostToUi::ExecutionResults {
        generation: QueryGeneration::INITIAL,
        items: vec![SearchResult {
            id: "action:test.apps.search".into(),
            title: "应用".into(),
            subtitle: None,
            icon: None,
            score: 0.5,
            entry: flick_domain::Entry::action(ActionId::from_static("test.apps.search")),
            group: None,
            highlight: None,
            facet: None,
            source: None,
            group_kind: flick_domain::ResultGroupKind::InputType,
        }],
    };
    let json = serde_json::to_string(&message).unwrap();
    let back: HostToUi = serde_json::from_str(&json).unwrap();
    match back {
        HostToUi::ExecutionResults { generation, items } => {
            assert_eq!(generation, QueryGeneration::INITIAL);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].title, "应用");
        }
        other => panic!("expected ExecutionResults, got {other:?}"),
    }
}
