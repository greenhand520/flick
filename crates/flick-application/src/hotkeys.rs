//! 快捷键服务：绑定表的增删查与触发分派。
//!
//! 绑定只保存稳定目标（`InvocationTarget`）；触发时统一走
//! [`InvocationService`]，因此快捷键、面板点击、CLI 最终落在同一条执行路径上。

use std::sync::RwLock;

use flick_domain::{
    Deadline, HotkeyBinding, InvocationId, InvocationRequest, InvocationResult,
    InvocationSource,
};

use crate::invocation::InvocationService;

/// 快捷键服务错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyServiceError {
    /// 同一个快捷键被绑到两个不同的目标上。
    DuplicateShortcut(String),
}

impl std::fmt::Display for HotkeyServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateShortcut(shortcut) => {
                write!(f, "shortcut '{shortcut}' is already bound")
            }
        }
    }
}

impl std::error::Error for HotkeyServiceError {}

/// 持有快捷键绑定并负责触发。
pub struct HotkeyService {
    invocation: InvocationService,
    bindings: RwLock<Vec<HotkeyBinding>>,
}

impl HotkeyService {
    /// 用既有绑定创建服务。
    pub fn new(invocation: InvocationService, bindings: Vec<HotkeyBinding>) -> Self {
        Self {
            invocation,
            bindings: RwLock::new(bindings),
        }
    }

    /// 当前全部绑定（快照）。
    pub fn bindings(&self) -> Vec<HotkeyBinding> {
        self.bindings
            .read()
            .expect("hotkey bindings poisoned")
            .clone()
    }

    /// 新增或覆盖一条绑定。
    ///
    /// 同一 `shortcut` 不允许指向两个不同的绑定；同 id 视为覆盖。
    pub fn set(&self, binding: HotkeyBinding) -> Result<(), HotkeyServiceError> {
        let mut bindings = self.bindings.write().expect("hotkey bindings poisoned");
        if bindings.iter().any(|existing| {
            existing.id != binding.id && existing.shortcut == binding.shortcut
        }) {
            return Err(HotkeyServiceError::DuplicateShortcut(binding.shortcut));
        }
        match bindings.iter_mut().find(|existing| existing.id == binding.id) {
            Some(existing) => *existing = binding,
            None => bindings.push(binding),
        }
        Ok(())
    }

    /// 删除一条绑定，返回是否真的存在。
    pub fn remove(&self, id: &str) -> bool {
        let mut bindings = self.bindings.write().expect("hotkey bindings poisoned");
        let before = bindings.len();
        bindings.retain(|binding| binding.id.as_str() != id);
        bindings.len() != before
    }

    /// 按 Portal 的快捷键 id 找到绑定。
    pub fn resolve(&self, shortcut_id: &str) -> Option<HotkeyBinding> {
        self.bindings
            .read()
            .expect("hotkey bindings poisoned")
            .iter()
            .find(|binding| binding.id.as_str() == shortcut_id)
            .cloned()
    }

    /// 触发一条绑定；找不到目标时返回 `None`（调用方负责提示失效）。
    pub async fn dispatch(&self, shortcut_id: &str) -> Option<InvocationResult> {
        let binding = self.resolve(shortcut_id)?;
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target: binding.target,
            source: InvocationSource::Hotkey,
            deadline: Deadline::from_secs(30),
        };
        Some(self.invocation.invoke(request).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use flick_domain::*;

    /// 只记录 invoke 的测试替身。
    struct StubRuntime {
        requests: Mutex<Vec<ActionRequest>>,
    }

    impl StubRuntime {
        fn new() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl crate::ports::RuntimePort for StubRuntime {
        async fn route(&self, _query: &str, _input_kind: InputType) -> Vec<RouteItem> {
            Vec::new()
        }
        async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
            self.requests.lock().unwrap().push(request);
            flick_domain::InvokeOutcome::Completed(ActionOutcome::Text("ok".into()))
        }
        async fn cancel(&self, _invocation_id: InvocationId) -> bool {
            false
        }
        async fn surface_event(
            &self,
            _session: SurfaceSessionId,
            _kind: SurfaceEventKind,
        ) -> Result<SurfaceReply, String> {
            Err("unsupported".into())
        }
        async fn surface_closed(&self, _session: SurfaceSessionId) {}
    }

    fn echo_target() -> InvocationTarget {
        InvocationTarget::action(ActionId::from_static("flick.builtin.echo.v1.echo"))
    }

    fn binding(id: &str, shortcut: &str) -> HotkeyBinding {
        HotkeyBinding::new(id, shortcut, echo_target(), "Echo").unwrap()
    }

    fn service() -> (HotkeyService, Arc<StubRuntime>) {
        let runtime = Arc::new(StubRuntime::new());
        let service = HotkeyService::new(InvocationService::new(runtime.clone()), Vec::new());
        (service, runtime)
    }

    #[test]
    fn set_replaces_same_id_and_rejects_conflicting_shortcut() {
        let (service, _) = service();
        service.set(binding("dev", "Ctrl+Alt+D")).unwrap();
        service.set(binding("dev", "Ctrl+Alt+E")).unwrap();
        assert_eq!(service.bindings().len(), 1);
        assert_eq!(service.bindings()[0].shortcut, "Ctrl+Alt+E");

        let error = service.set(binding("other", "Ctrl+Alt+E")).unwrap_err();
        assert_eq!(error, HotkeyServiceError::DuplicateShortcut("Ctrl+Alt+E".into()));
    }

    #[test]
    fn remove_reports_whether_binding_existed() {
        let (service, _) = service();
        service.set(binding("dev", "Ctrl+Alt+D")).unwrap();
        assert!(service.remove("dev"));
        assert!(!service.remove("dev"));
        assert!(service.resolve("dev").is_none());
    }

    #[tokio::test]
    async fn dispatch_invokes_target_with_hotkey_source() {
        let (service, runtime) = service();
        service.set(binding("dev", "Ctrl+Alt+D")).unwrap();

        let result = service.dispatch("dev").await.expect("binding exists");
        assert!(matches!(result, InvocationResult::Completed(ActionOutcome::Text(_))));

        let requests = runtime.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].source, ActionSource::SystemEvent);
        assert_eq!(requests[0].source, flick_domain::ActionSource::SystemEvent);
    }

    #[tokio::test]
    async fn dispatch_unknown_shortcut_returns_none() {
        let (service, runtime) = service();
        assert!(service.dispatch("missing").await.is_none());
        assert!(runtime.requests.lock().unwrap().is_empty());
    }
}
