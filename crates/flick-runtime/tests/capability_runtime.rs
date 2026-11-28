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
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
            capabilities: vec![],
            capability_dependencies: self.dependency.clone().into_iter().collect(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.caller.v1.run"),
                "Run",
                vec![],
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
        output_schema: InputSchema::default(),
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
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
            capabilities: vec![self.descriptor.clone()],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.provider.v1.run"),
                "Run",
                vec![],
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
