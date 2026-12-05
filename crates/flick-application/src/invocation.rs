//! 统一调用入口。
//!
//! 搜索面板点击、快捷键、CLI、插件互调最终都构造一个 `InvocationRequest`，
//! 由这里的 `InvocationService` 翻译成 Runtime 能执行的具体操作。这样
//! 「调用」只在一处收口，后续接入 Surface 目标、权限与 `NeedsInput` 时
//! 不需要再改协议与协调器。

use std::sync::Arc;

use flick_domain::{
    ActionRequest, ActionSource, InvocationRequest, InvocationResult, InvocationSource,
    InvocationTarget,
};

use crate::ports::RuntimePort;

/// 把 `InvocationSource` 映射到执行阶段使用的 `ActionSource`。
fn action_source_for(source: &InvocationSource) -> ActionSource {
    match source {
        // 搜索面板与宿主内部都按 UI 发起的动作处理。
        InvocationSource::Search | InvocationSource::Internal => ActionSource::Ui,
        // 快捷键由系统事件触发。
        InvocationSource::Hotkey => ActionSource::SystemEvent,
        InvocationSource::Cli => ActionSource::Cli,
        InvocationSource::Plugin { .. } => ActionSource::Plugin,
        InvocationSource::SystemEvent => ActionSource::SystemEvent,
        InvocationSource::Mcp => ActionSource::Mcp,
    }
}

/// 统一调用服务：持有 Runtime 端口，负责把调用请求落到具体执行路径。
pub struct InvocationService {
    /// 下游 Runtime 适配器。
    runtime: Arc<dyn RuntimePort>,
}

impl InvocationService {
    /// 创建服务。
    pub fn new(runtime: Arc<dyn RuntimePort>) -> Self {
        Self { runtime }
    }

    /// 执行一次调用。
    ///
    /// Action 目标翻译成 `ActionRequest` 交给 `RuntimePort::invoke`；
    /// Surface 目标交给 `RuntimePort::open_surface` 打开会话。
    pub async fn invoke(&self, request: InvocationRequest) -> InvocationResult {
        self.dispatch(request, false).await
    }

    /// 执行一次调用，但只取动作产出的数据。
    ///
    /// `InvocationTarget::Action` 且动作返回 `ActionOutcome::OpenSurface` 时，
    /// 结果保持 `Completed(OpenSurface { surface_id, params })`：`params` 就是
    /// 本该送进窗口的数据，调用方（如 CLI）可直接读取而无需打开窗口。
    /// Surface 目标不受影响，仍会打开窗口——目标是 Surface 就是明确要窗口。
    pub async fn invoke_data_only(&self, request: InvocationRequest) -> InvocationResult {
        self.dispatch(request, true).await
    }

    async fn dispatch(&self, request: InvocationRequest, data_only: bool) -> InvocationResult {
        match &request.target {
            InvocationTarget::Action { action_id, input } => {
                let action_request = ActionRequest {
                    invocation_id: request.invocation_id,
                    action_id: action_id.clone(),
                    input: input.clone(),
                    source: action_source_for(&request.source),
                    deadline: request.deadline,
                };
                let outcome = if data_only {
                    self.runtime.invoke_data_only(action_request).await
                } else {
                    self.runtime.invoke(action_request).await
                };
                match outcome {
                    // 动作请求打开 Surface：运行时已渲染完成，直接透传。
                    flick_domain::InvokeOutcome::SurfaceOpened(open) => {
                        InvocationResult::SurfaceOpened(open)
                    }
                    // 动作缺参：把提交目标与提示转成结构化结果，由协调器进入搜索模式。
                    flick_domain::InvokeOutcome::Completed(flick_domain::ActionOutcome::NeedsInput {
                        field: _,
                        label,
                        placeholder,
                        prefill,
                    }) => InvocationResult::NeedsInput {
                        submit: request.target.clone(),
                        schema: flick_domain::InputSchema::empty(),
                        prefill: prefill.clone(),
                        ui: flick_domain::InputPromptUi {
                            icon: None,
                            label,
                            placeholder,
                        },
                    },
                    flick_domain::InvokeOutcome::Completed(other) => InvocationResult::Completed(other),
                }
            }
            InvocationTarget::Surface {
                plugin_id,
                surface_id,
                params,
            } => match self.runtime.open_surface(plugin_id, surface_id, params).await {
                Ok(open) => InvocationResult::SurfaceOpened(open),
                Err(message) => InvocationResult::Invalid { message },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;

    use async_trait::async_trait;
    use flick_domain::{
        ActionId, ActionInput, ActionOutcome, Deadline, InvocationId, RouteItem, SurfaceSessionId,
    };

    /// 只关心 `invoke` 的测试替身，其它端口方法给最小实现。
    struct FakeRuntime {
        /// 记录收到的动作请求。
        requests: Mutex<Vec<ActionRequest>>,
        /// 预置的 Surface 打开结果。
        surface: Mutex<Option<Result<flick_domain::SurfaceOpen, String>>>,
        /// 记录走「只取数据」路径的次数。
        data_only_calls: Mutex<usize>,
    }

    impl FakeRuntime {
        fn new() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                surface: Mutex::new(None),
                data_only_calls: Mutex::new(0),
            }
        }
    }

    impl FakeRuntime {
        /// 可配置的 Surface 打开结果。
        fn with_surface(open: Result<flick_domain::SurfaceOpen, String>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                surface: Mutex::new(Some(open)),
                data_only_calls: Mutex::new(0),
            }
        }
    }

    #[async_trait]
    impl RuntimePort for FakeRuntime {
        async fn route(&self, _query: &str, _input_kind: flick_domain::InputType) -> Vec<RouteItem> {
            Vec::new()
        }

        async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
            self.requests.lock().unwrap().push(request);
            flick_domain::InvokeOutcome::Completed(ActionOutcome::Notice {
                message: "done".to_string(),
            })
        }

        /// 真实运行时会把 `OpenSurface` 转成会话；这里只回传动作结果，
        /// 用于验证「只取数据」路径不经过 `open_surface`。
        async fn invoke_data_only(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
            *self.data_only_calls.lock().unwrap() += 1;
            self.requests.lock().unwrap().push(request);
            flick_domain::InvokeOutcome::Completed(ActionOutcome::OpenSurface {
                surface_id: "emoji".to_string(),
                params: [("query".to_string(), "smile".to_string())]
                    .into_iter()
                    .collect(),
            })
        }

        async fn cancel(&self, _invocation_id: InvocationId) -> bool {
            false
        }

        async fn open_surface(
            &self,
            _plugin_id: &str,
            surface_id: &str,
            _params: &std::collections::BTreeMap<String, String>,
        ) -> Result<flick_domain::SurfaceOpen, String> {
            match self.surface.lock().unwrap().take() {
                Some(result) => result,
                None => Err(format!("未注册的 Surface：{surface_id}")),
            }
        }

        async fn surface_closed(&self, _session: SurfaceSessionId) {}
    }

    /// 构造一个 Action 目标的调用请求。
    fn action_request(source: InvocationSource) -> InvocationRequest {
        InvocationRequest {
            invocation_id: InvocationId::new(),
            target: InvocationTarget::action_with_input(
                ActionId::from_static("flick.builtin.echo.v1.echo"),
                ActionInput::plain_text("hi"),
            ),
            source,
            deadline: Deadline::from_secs(30),
        }
    }

    #[tokio::test]
    async fn action_target_invokes_runtime() {
        let runtime = Arc::new(FakeRuntime::new());
        let service = InvocationService::new(runtime.clone());
        let result = service.invoke(action_request(InvocationSource::Search)).await;

        assert!(matches!(result, InvocationResult::Completed(_)));
        let requests = runtime.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].action_id.as_str(), "flick.builtin.echo.v1.echo");
        assert_eq!(requests[0].input.text, "hi");
        assert_eq!(requests[0].source, ActionSource::Ui);
    }

    #[tokio::test]
    async fn cli_source_maps_to_action_source_cli() {
        let runtime = Arc::new(FakeRuntime::new());
        let service = InvocationService::new(runtime.clone());
        service.invoke(action_request(InvocationSource::Cli)).await;

        let requests = runtime.requests.lock().unwrap();
        assert_eq!(requests[0].source, ActionSource::Cli);
    }

    #[tokio::test]
    async fn data_only_returns_surface_params_without_opening() {
        let runtime = Arc::new(FakeRuntime::new());
        let service = InvocationService::new(runtime.clone());
        let result = service
            .invoke_data_only(action_request(InvocationSource::Cli))
            .await;

        match result {
            InvocationResult::Completed(ActionOutcome::OpenSurface { surface_id, params }) => {
                assert_eq!(surface_id, "emoji");
                assert_eq!(params.get("query").map(String::as_str), Some("smile"));
            }
            other => panic!("expected Completed(OpenSurface), got {other:?}"),
        }
        // 走的是不建会话的路径：`open_surface` 未被消费（预置结果仍在）。
        assert_eq!(*runtime.data_only_calls.lock().unwrap(), 1);
        assert!(runtime.surface.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn surface_target_without_handler_is_invalid() {
        let runtime = Arc::new(FakeRuntime::new());
        let service = InvocationService::new(runtime.clone());
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target: InvocationTarget::surface("flick.builtin.plugin_page", "flick.plugin.page"),
            source: InvocationSource::Search,
            deadline: Deadline::from_secs(30),
        };

        let result = service.invoke(request).await;
        assert!(matches!(result, InvocationResult::Invalid { .. }));
        assert!(runtime.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn surface_target_opens_session() {
        let session_id = SurfaceSessionId::new();
        let runtime = Arc::new(FakeRuntime::with_surface(Ok(flick_domain::SurfaceOpen {
            surface_id: "flick.plugin.page".into(),
            session_id,
            needs_search: false,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            geometry: None,
        })));
        let service = InvocationService::new(runtime);
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target: InvocationTarget::surface("flick.builtin.plugin_page", "flick.plugin.page"),
            source: InvocationSource::Search,
            deadline: Deadline::from_secs(30),
        };

        let result = service.invoke(request).await;
        assert!(matches!(
            result,
            InvocationResult::SurfaceOpened(open) if open.session_id == session_id
        ));
    }
}
