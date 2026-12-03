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
    let runtime = Arc::new(ActionRuntime::new(
        Arc::new(flick_adapters_linux::host_info::collect_host_info()),
        Arc::new(flick_domain::NoopPaths),
    ));
    if let Err(error) = flick_builtins::register_builtin(&runtime).await {
        eprintln!("[demo] register builtin plugins failed: {error:?}");
        return;
    }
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
                let results: Vec<flick_domain::SearchResult> =
                    items.iter().map(flick_search::project_route_item).collect();
                let _ = host_tx.send(HostToUi::Routes {
                    generation,
                    items: results,
                });
                let execution_items = runtime.search_invoke(generation, action_input).await;
                if !execution_items.is_empty() {
                    let results: Vec<flick_domain::SearchResult> = execution_items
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
                target,
                ..
            } => {
                // demo 外壳只支持 Action 目标；Surface 目标留给正式外壳。
                let outcome = match target {
                    InvocationTarget::Action { action_id, input } => {
                        let request = ActionRequest {
                            invocation_id,
                            action_id,
                            input,
                            source: flick_domain::ActionSource::Ui,
                            deadline: Deadline::from_secs(30),
                        };
                        match runtime.invoke(request).await {
                            flick_domain::InvokeOutcome::Completed(outcome) => outcome,
                            flick_domain::InvokeOutcome::SurfaceOpened(open) => {
                                let _ = host_tx.send(HostToUi::SurfaceOpened {
                                    from_session_id: None,
                                    surface_id: open.surface_id.clone(),
                                    open,
                                });
                                return;
                            }
                        }
                    }
                    InvocationTarget::Surface { surface_id, .. } => {
                        ActionOutcome::Error(ActionError::UnknownAction {
                            action_id: surface_id,
                        })
                    }
                };
                let _ = host_tx.send(HostToUi::InvocationCompleted {
                    invocation_id,
                    outcome,
                });
            }
            UiToHost::ExecutionActivated {
                generation: _,
                parent_action_id,
                invocation_id,
                item_id,
                event,
            } => {
                let item_id = item_id.unwrap_or_default();
                if let Some(outcome) = runtime
                    .execution_event(
                        parent_action_id,
                        &item_id,
                        event,
                        flick_domain::ActionInput::none(),
                    )
                    .await
                {
                    let _ = host_tx.send(HostToUi::InvocationCompleted {
                        invocation_id,
                        outcome,
                    });
                }
            }
            UiToHost::Cancel { .. } => {}
            UiToHost::SearchPanelClosed => {
                eprintln!("[demo] search panel closed");
            }
            UiToHost::SurfaceEvent { session_id, kind } => {
                match runtime.surface_event(session_id, kind).await {
                    Ok(flick_domain::SurfaceReply::Content(content)) => {
                        let _ = host_tx.send(HostToUi::SurfaceUpdated {
                            session_id,
                            content,
                        });
                    }
                    Ok(flick_domain::SurfaceReply::Navigate { .. }) => {}
                    Err(err) => {
                        let _ = host_tx.send(HostToUi::SurfaceFailed {
                            session_id,
                            message: err.message,
                        });
                    }
                }
            }
            UiToHost::SurfaceClosed { session_id } => {
                runtime.surface_closed(session_id).await;
            }
            // demo 不维护 Surface 返回栈。
            UiToHost::SurfaceNavigate { .. } | UiToHost::SurfaceBack { .. } => {}
            // demo 不持久化主题。
            UiToHost::SetTheme { .. } => {}
            // demo 不实现主页。
            UiToHost::HomeRequest { .. }
            | UiToHost::InvokeAction { .. }
            | UiToHost::SetSetting { .. }
            | UiToHost::ResetSetting { .. }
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
    flick_shell_gpui::run_with_theme(ui_tx, host_rx, initial);
}
