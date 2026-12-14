//! Capability 门禁与调用链测试（Phase 5）。

use std::sync::Arc;

use async_trait::async_trait;
use flick_domain::{
    ActionDescriptor, ActionId, ActionInput, ActionOutcome, CapabilityDependency,
    CapabilityDescriptor, CapabilityError, CapabilityId, CapabilityRequest, CapabilityResponse,
    CapabilityVersion, ConcurrencyPolicy, DependencyRequirement, InputSchema, PluginContext,
    PluginKind, PluginManifest, PluginProfile, SurfaceKind,
};
use flick_runtime::{ActionRuntime, CapabilityHandler, CapabilitySpec};

/// 一个总是返回固定文本的能力提供方。
#[allow(dead_code)]
struct EchoCapability {
    callable: bool,
    major: u32,
}

#[async_trait]
impl CapabilityHandler for EchoCapability {
    async fn invoke(
        &self,
        request: CapabilityRequest,
        _ctx: PluginContext,
    ) -> Result<CapabilityResponse, CapabilityError> {
        let text = request.input.text.clone();
        Ok(CapabilityResponse {
            output: ActionOutcome::Text(text),
        })
    }
}

/// 一个声明能力依赖的调用方插件。
struct CallerPlugin {
    dependency: Option<CapabilityDependency>,
}

impl flick_runtime::Plugin for CallerPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.caller".into(),
            name: "Caller".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: self.dependency.clone().into_iter().collect(),
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.caller.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Noop),
        }]
    }
}

struct Noop;

#[async_trait]
impl flick_runtime::ActionHandler for Noop {
    async fn invoke(
        &self,
        _request: flick_domain::ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, flick_domain::ActionError> {
        Ok(ActionOutcome::Notice {
            message: "noop".into(),
        })
    }
}

fn descriptor(id: &str, major: u32, plugin_callable: bool) -> CapabilityDescriptor {
    CapabilityDescriptor {
        id: CapabilityId::new(id).unwrap(),
        version: CapabilityVersion::new(major),
        title: "Echo".into(),
        description: "echo text".into(),
        input_schema: InputSchema::default(),
        plugin_callable,
    }
}

/// 提供方插件。
struct ProviderPlugin {
    descriptor: CapabilityDescriptor,
}

impl flick_runtime::Plugin for ProviderPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.provider".into(),
            name: "Provider".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![self.descriptor.clone()],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.provider.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Noop),
        }]
    }

    fn capabilities(&self) -> Vec<CapabilitySpec> {
        vec![CapabilitySpec {
            descriptor: self.descriptor.clone(),
            handler: Arc::new(EchoCapability {
                callable: self.descriptor.plugin_callable,
                major: self.descriptor.version.major,
            }),
        }]
    }
}

fn request(text: &str) -> CapabilityRequest {
    CapabilityRequest {
        capability: CapabilityId::new("com.test.echo").unwrap(),
        input: ActionInput::plain_text(text),
    }
}

fn dependency(version: Option<u32>) -> CapabilityDependency {
    CapabilityDependency {
        id: CapabilityId::new("com.test.echo").unwrap(),
        requirement: DependencyRequirement::Required,
        version: version.map(CapabilityVersion::new),
    }
}

#[tokio::test]
async fn declared_and_available_capability_runs() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&CallerPlugin {
            dependency: Some(dependency(Some(1))),
        })
        .await
        .unwrap();

    let response = runtime
        .resolve_capability("test.caller", &request("hello"))
        .await
        .expect("capability runs");
    assert!(matches!(response.output, ActionOutcome::Text(ref text) if text == "hello"));
}

#[tokio::test]
async fn undeclared_dependency_is_rejected() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&CallerPlugin { dependency: None })
        .await
        .unwrap();

    let error = runtime
        .resolve_capability("test.caller", &request("x"))
        .await
        .unwrap_err();
    assert!(matches!(error, CapabilityError::NotDeclared { .. }));
}

#[tokio::test]
async fn version_mismatch_is_rejected() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&CallerPlugin {
            dependency: Some(dependency(Some(2))),
        })
        .await
        .unwrap();

    let error = runtime
        .resolve_capability("test.caller", &request("x"))
        .await
        .unwrap_err();
    assert!(matches!(error, CapabilityError::VersionMismatch { .. }));
}

#[tokio::test]
async fn not_callable_capability_is_rejected() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, false),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&CallerPlugin {
            dependency: Some(dependency(None)),
        })
        .await
        .unwrap();

    let error = runtime
        .resolve_capability("test.caller", &request("x"))
        .await
        .unwrap_err();
    assert!(matches!(error, CapabilityError::NotCallable { .. }));
}

#[tokio::test]
async fn unknown_capability_is_rejected() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&CallerPlugin {
            dependency: Some(dependency(None)),
        })
        .await
        .unwrap();

    let error = runtime
        .resolve_capability("test.caller", &request("x"))
        .await
        .unwrap_err();
    assert!(matches!(error, CapabilityError::UnknownCapability { .. }));
}

#[tokio::test]
async fn surface_kind_import_guard() {
    // 占位：确保 `SurfaceKind` 在本 crate 依赖中可用（避免未使用导入告警）。
    let _ = SurfaceKind::Panel;
}

/// 记录「自己是以谁的身份被调用」的提供方，用来验证提供方上下文归属。
struct RecordingCapability;

/// 提供方把上下文归属、嵌套调用器暴露给调用方。
struct RecordingProviderPlugin {
    descriptor: CapabilityDescriptor,
}

#[async_trait]
impl CapabilityHandler for RecordingCapability {
    async fn invoke(
        &self,
        request: CapabilityRequest,
        ctx: PluginContext,
    ) -> Result<CapabilityResponse, CapabilityError> {
        // 提供方内部再调用能力时必须拿到自己的调用器，否则无法组合。
        let nested_has_invoker = ctx.capability_invoker().is_some();
        Ok(CapabilityResponse {
            output: ActionOutcome::Data(serde_json::json!({
                "text": request.input.text,
                "plugin_id": ctx.plugin_id(),
                "nested_has_invoker": nested_has_invoker,
            })),
        })
    }
}

impl flick_runtime::Plugin for RecordingProviderPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.recorder".into(),
            name: "Recorder".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![self.descriptor.clone()],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.recorder.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Noop),
        }]
    }

    fn capabilities(&self) -> Vec<CapabilitySpec> {
        vec![CapabilitySpec {
            descriptor: self.descriptor.clone(),
            handler: Arc::new(RecordingCapability),
        }]
    }
}

/// 动作里拿到调用器并转调能力的插件。
struct InvokerCallerPlugin {
    dependency: Option<CapabilityDependency>,
}

impl flick_runtime::Plugin for InvokerCallerPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.invoker".into(),
            name: "Invoker".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: self.dependency.clone().into_iter().collect(),
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.invoker.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(InvokerCaller),
        }]
    }
}

/// 动作处理器：只经 `ctx.capability_invoker()` 调能力。
struct InvokerCaller;

#[async_trait]
impl flick_runtime::ActionHandler for InvokerCaller {
    async fn invoke(
        &self,
        _request: flick_domain::ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, flick_domain::ActionError> {
        let Some(invoker) = ctx.capability_invoker() else {
            return Err(flick_domain::ActionError::Unavailable {
                reason: "missing invoker".into(),
            });
        };
        invoker
            .invoke(
                CapabilityId::new("com.test.echo").unwrap(),
                ActionInput::plain_text("from-action"),
            )
            .await
            .map_err(|error| flick_domain::ActionError::Unavailable {
                reason: error.to_string(),
            })
    }
}

fn action_request(action_id: &'static str) -> flick_domain::ActionRequest {
    flick_domain::ActionRequest {
        invocation_id: flick_domain::InvocationId::new(),
        action_id: ActionId::from_static(action_id),
        input: ActionInput::none(),
        source: flick_domain::ActionSource::Plugin,
        deadline: flick_domain::Deadline::from_secs(5),
    }
}

#[tokio::test]
async fn action_context_carries_capability_invoker() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&InvokerCallerPlugin {
            dependency: Some(dependency(Some(1))),
        })
        .await
        .unwrap();

    match runtime.invoke(action_request("test.invoker.v1.run")).await {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Text(text)) => {
            assert_eq!(text, "from-action")
        }
        other => panic!("expected echo text, got {other:?}"),
    }
}

#[tokio::test]
async fn capability_invoker_is_bound_to_caller_identity() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&ProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    // 调用方没声明依赖：动作里的调用器必须按 test.invoker 身份被拒。
    runtime
        .register_plugin(&InvokerCallerPlugin { dependency: None })
        .await
        .unwrap();

    match runtime.invoke(action_request("test.invoker.v1.run")).await {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(
            flick_domain::ActionError::Unavailable { reason },
        )) => {
            assert!(reason.contains("test.invoker"), "reason: {reason}");
        }
        other => panic!("expected NotDeclared mapped to Unavailable, got {other:?}"),
    }
}

#[tokio::test]
async fn provider_context_belongs_to_provider() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&RecordingProviderPlugin {
            descriptor: descriptor("com.test.echo", 1, true),
        })
        .await
        .unwrap();
    runtime
        .register_plugin(&CallerPlugin {
            dependency: Some(dependency(Some(1))),
        })
        .await
        .unwrap();

    let response = runtime
        .resolve_capability("test.caller", &request("hello"))
        .await
        .expect("capability runs");
    let ActionOutcome::Data(value) = response.output else {
        panic!("expected data output");
    };
    assert_eq!(value["plugin_id"], "test.recorder");
    assert_eq!(value["nested_has_invoker"], true);
}

/// 自我递归的能力：每次被调用都继续调用自己。
struct RecursiveCapability;

#[async_trait]
impl CapabilityHandler for RecursiveCapability {
    async fn invoke(
        &self,
        _request: CapabilityRequest,
        ctx: PluginContext,
    ) -> Result<CapabilityResponse, CapabilityError> {
        let invoker = ctx
            .capability_invoker()
            .ok_or(CapabilityError::ProviderUnavailable {
                plugin_id: "test.recursive".into(),
            })?;
        invoker
            .invoke(
                CapabilityId::new("com.test.recursive").unwrap(),
                ActionInput::none(),
            )
            .await
            .map(|output| CapabilityResponse { output })
    }
}

/// 递归能力提供方：manifest 里声明依赖自己，门禁才能放行嵌套调用。
struct RecursiveProviderPlugin;

impl flick_runtime::Plugin for RecursiveProviderPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.recursive".into(),
            name: "Recursive".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![descriptor("com.test.recursive", 1, true)],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
            capability_dependencies: vec![CapabilityDependency {
                id: CapabilityId::new("com.test.recursive").unwrap(),
                requirement: DependencyRequirement::Required,
                version: Some(CapabilityVersion::new(1)),
            }],
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.recursive.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Noop),
        }]
    }

    fn capabilities(&self) -> Vec<CapabilitySpec> {
        vec![CapabilitySpec {
            descriptor: descriptor("com.test.recursive", 1, true),
            handler: Arc::new(RecursiveCapability),
        }]
    }
}

#[tokio::test]
async fn nested_capability_depth_is_bounded() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&RecursiveProviderPlugin)
        .await
        .unwrap();

    let error = runtime
        .resolve_capability(
            "test.recursive",
            &CapabilityRequest {
                capability: CapabilityId::new("com.test.recursive").unwrap(),
                input: ActionInput::none(),
            },
        )
        .await
        .unwrap_err();
    match error {
        CapabilityError::DepthExceeded { depth } => {
            assert_eq!(depth, flick_runtime::MAX_CAPABILITY_DEPTH + 1)
        }
        other => panic!("expected DepthExceeded, got {other:?}"),
    }
}
