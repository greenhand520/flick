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
    /// 当前只支持 Action 目标：翻译成 `ActionRequest` 后交给
    /// `RuntimePort::invoke`。Surface 目标的打开流程尚未实现（P4），
    /// 返回 `Invalid` 而不是静默失败。
    pub async fn invoke(&self, request: InvocationRequest) -> InvocationResult {
        match &request.target {
            InvocationTarget::Action { action_id, input } => {
                let action_request = ActionRequest {
                    invocation_id: request.invocation_id,
                    action_id: action_id.clone(),
                    input: input.clone(),
                    caller: request.caller.clone(),
                    source: action_source_for(&request.source),
                    deadline: request.deadline,
                };
                InvocationResult::Completed(self.runtime.invoke(action_request).await)
            }
            InvocationTarget::Surface { .. } => InvocationResult::Invalid {
                message: "Surface 目标的打开流程尚未实现（P4）".to_string(),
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
        ActionId, ActionInput, ActionOutcome, Caller, Deadline, InvocationId, RouteItem,
        SurfaceContent, SurfaceEventKind, SurfaceSessionId,
    };

    /// 只关心 `invoke` 的测试替身，其它端口方法给最小实现。
    struct FakeRuntime {
        /// 记录收到的动作请求。
        requests: Mutex<Vec<ActionRequest>>,
    }

    impl FakeRuntime {
        fn new() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl RuntimePort for FakeRuntime {
        async fn route(&self, _query: &str, _input_kind: flick_domain::InputType) -> Vec<RouteItem> {
            Vec::new()
        }

        async fn invoke(&self, request: ActionRequest) -> ActionOutcome {
            self.requests.lock().unwrap().push(request);
            ActionOutcome::Notice {
                message: "done".to_string(),
            }
        }

        async fn cancel(&self, _invocation_id: InvocationId) -> bool {
            false
        }

        async fn surface_event(
            &self,
            _session: SurfaceSessionId,
            _kind: SurfaceEventKind,
        ) -> Result<SurfaceContent, String> {
            Err("not implemented".to_string())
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
            caller: Caller::ui("search-panel"),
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
    async fn surface_target_is_rejected_until_p4() {
        let runtime = Arc::new(FakeRuntime::new());
        let service = InvocationService::new(runtime.clone());
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target: InvocationTarget::surface("flick.plugin.page"),
            source: InvocationSource::Search,
            caller: Caller::ui("search-panel"),
            deadline: Deadline::from_secs(30),
        };

        let result = service.invoke(request).await;
        assert!(matches!(result, InvocationResult::Invalid { .. }));
        assert!(runtime.requests.lock().unwrap().is_empty());
    }
}
