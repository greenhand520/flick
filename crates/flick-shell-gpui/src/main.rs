//! 可运行 demo：内置真实的 `ActionRuntime`（echo + host 等内置插件），不依赖 daemon。

use std::sync::Arc;

use flick_domain::*;
use flick_runtime::ActionRuntime;
use tokio::sync::mpsc;

async fn fake_host(
    host_tx: mpsc::UnboundedSender<HostToUi>,
    mut ui_rx: mpsc::UnboundedReceiver<UiToHost>,
) {
    // 使用与 daemon 相同的运行时与内置插件，让 demo 的路由/调用行为贴近真实。
    let platform = flick_shell_gpui::platform::platform();
    let runtime = Arc::new(ActionRuntime::new(
        platform.host_info.collect_host_info().into(),
        Arc::new(NoopPaths),
    ));
    // 内置插件注册失败只记录并跳过，不阻断 demo 启动。
    flick_builtins::register_builtin(&runtime).await;
    runtime.activate_all_plugins().await;

    // 模拟一次全局快捷键唤出面板。
    let _ = host_tx.send(HostToUi::ShowSearchPanel {
        activation_token: None,
    });

    while let Some(message) = ui_rx.recv().await {
        match message {
            UiToHost::QueryChanged { generation, input } => {
                let action_input = input.to_action_input();
                let context = InputContext::from_snapshot(generation, &input);
                if !input.files.is_empty() || input.image.is_some() {
                    eprintln!(
                        "[demo] input kind={:?} source={:?} files={} image={}",
                        input.kind,
                        input.source,
                        input.files.len(),
                        input.image.is_some()
                    );
                }
                // 与协调器同构的两阶段：先出候选，再补执行项。
                let items = runtime.route_input(&context).await;
                let results: Vec<SearchResult> =
                    items.iter().map(flick_search::project_route_item).collect();
                let _ = host_tx.send(HostToUi::Routes {
                    generation,
                    items: results,
                });
                let execution_items = runtime.search_invoke(generation, action_input).await;
                if !execution_items.is_empty() {
                    let results: Vec<SearchResult> = execution_items
                        .iter()
                        .map(flick_search::project_route_item)
                        .collect();
                    let _ = host_tx.send(HostToUi::ExecutionResults {
                        generation,
                        items: results,
                    });
                }
            }
            UiToHost::Invoke {
                invocation_id,
                entry,
                ..
            } => {
                // demo 外壳只支持 Action 条目；Surface 条目留给正式外壳。
                let outcome = match entry {
                    Entry::Invocation(inv) => {
                        let action_id = inv.action_id;
                        let input = inv.input;
                        let request = ActionRequest {
                            invocation_id,
                            action_id,
                            input,
                            source: ActionSource::Ui,
                            deadline: Deadline::from_secs(30),
                        };
                        match runtime.invoke(request).await {
                            InvokeOutcome::Completed(outcome) => outcome,
                            InvokeOutcome::SurfaceOpened(open) => {
                                let _ = host_tx.send(HostToUi::SurfaceOpened {
                                    from_session_id: None,
                                    surface_id: open.surface_id.clone(),
                                    open,
                                });
                                return;
                            }
                        }
                    }
                    Entry::Surface(target) => {
                        ActionOutcome::Error(ActionError::UnknownAction {
                            action_id: target
                                .action_id()
                                .map(|id| id.to_string())
                                .unwrap_or_default(),
                        })
                    }
                };
                let _ = host_tx.send(HostToUi::InvocationCompleted {
                    invocation_id,
                    plugin_icon: None,
                    outcome,
                });
            }
            UiToHost::Cancel { .. } => {}
            UiToHost::SearchPanelClosed => {
                eprintln!("[demo] search panel closed");
            }
            UiToHost::Surface(SurfaceEvent::Closed { session_id }) => {
                runtime.surface_closed(session_id).await;
            }
            // demo 不维护 Surface 返回栈，也不替插件改窗口尺寸。
            UiToHost::Surface(SurfaceEvent::Navigate { .. } | SurfaceEvent::Back { .. }) => {}
            UiToHost::Surface(SurfaceEvent::Resized { .. }) => {}
            // demo 顶层打开 Surface：直接调 runtime.open_surface 并回送事件。
            UiToHost::OpenSurface {
                plugin_id,
                surface_id,
                params,
            } => {
                match runtime
                    .open_surface(plugin_id.as_str(), &surface_id, &params)
                    .await
                {
                    Ok(open) => {
                        let _ = host_tx.send(HostToUi::SurfaceOpened {
                            from_session_id: None,
                            surface_id,
                            open,
                        });
                    }
                    Err(error) => eprintln!("[demo] open surface failed: {error}"),
                }
            }
            // demo 不持久化主题。
            UiToHost::SetTheme { .. } => {}
            // demo 不实现桌面通知。
            UiToHost::Surface(SurfaceEvent::Notice { .. }) => {}
            // demo 不处理「Surface 找不到」。
            UiToHost::SurfaceNotFound { .. } => {}
            // demo 不实现主页。
            UiToHost::HomeRequest { .. }
            | UiToHost::SetSetting { .. }
            | UiToHost::ResetSetting { .. }
            | UiToHost::ImportTheme { .. }
            | UiToHost::SuspendShortcuts { .. } => {}
        }
    }
}

fn main() {
    let (ui_tx, ui_rx) = mpsc::unbounded_channel::<UiToHost>();
    let (host_tx, host_rx) = mpsc::unbounded_channel::<HostToUi>();

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build host runtime");
        rt.block_on(fake_host(host_tx, ui_rx));
    });

    let initial = flick_shell_gpui::detect_initial_theme();
    let platform = flick_shell_gpui::platform::platform();
    flick_shell_gpui::run_with_theme(ui_tx, host_rx, initial, platform.screen.clone());
}
