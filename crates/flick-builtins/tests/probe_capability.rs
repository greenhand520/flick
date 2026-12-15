//! 集成测试：能力探针插件经宿主解析器调用主机信息能力。
//!
//! 真实的 host_info 是外部插件（`plugins/flick-plugin-host_info`），内置
//! 测试里用一个同为 `com.flick.host_info.system_report` 的提供方替身，
//! 断言的是「声明依赖 → 门禁 → 提供方执行 → 数据回传」这条链路，而不是
//! 主机信息的具体内容。

use std::sync::Arc;

use async_trait::async_trait;
use flick_builtins::probe::{
    HOST_REPORT_CAPABILITY, PROBE_HOST_REPORT_ACTION_ID, PROBE_PLUGIN_ID, ProbePlugin,
};
use flick_domain::{
    ActionDescriptor, ActionId, ActionInput, ActionOutcome, ActionRequest, ActionSource,
    CapabilityDescriptor, CapabilityId, CapabilityRequest, CapabilityResponse, CapabilityVersion,
    ConcurrencyPolicy, Deadline, InputSchema, InvocationId, PluginContext, PluginKind,
    PluginManifest, PluginProfile,
};
use flick_runtime::{ActionRuntime, CapabilityHandler, CapabilitySpec, Plugin};

/// 提供方替身：返回带 `os_name` 的固定数据，模拟 host_info 能力。
struct FakeHostReport;

#[async_trait]
impl CapabilityHandler for FakeHostReport {
    async fn invoke(
        &self,
        _request: CapabilityRequest,
        _ctx: PluginContext,
    ) -> Result<CapabilityResponse, flick_domain::CapabilityError> {
        Ok(CapabilityResponse {
            output: ActionOutcome::Data(serde_json::json!({
                "os_name": "Arch Linux",
                "kernel": "6.12.0",
            })),
        })
    }
}

struct FakeHostReportPlugin;

impl Plugin for FakeHostReportPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "test.host_report".into(),
            name: "HostReport".into(),
            author: "test".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec![],
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![CapabilityDescriptor {
                id: CapabilityId::from_static(HOST_REPORT_CAPABILITY),
                version: CapabilityVersion { major: 1 },
                title: "Host report".into(),
                description: "fake".into(),
                input_schema: InputSchema::empty(),
                plugin_callable: true,
            }],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        vec![flick_runtime::ActionSpec {
            remote: false,
            descriptor: ActionDescriptor::new(
                ActionId::from_static("test.host_report.v1.run"),
                "Run",
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Noop),
        }]
    }

    fn capabilities(&self) -> Option<Vec<CapabilitySpec>> {
        Some(vec![CapabilitySpec {
            descriptor: self.manifest().capabilities[0].clone(),
            handler: Arc::new(FakeHostReport),
        }])
    }
}

struct Noop;

#[async_trait]
impl flick_runtime::ActionHandler for Noop {
    async fn invoke(
        &self,
        _request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, flick_domain::ActionError> {
        Ok(ActionOutcome::Notice {
            message: "noop".into(),
        })
    }
}

fn probe_request() -> ActionRequest {
    ActionRequest {
        invocation_id: InvocationId::new(),
        action_id: ActionId::from_static(PROBE_HOST_REPORT_ACTION_ID),
        input: ActionInput::none(),
        source: ActionSource::Plugin,
        deadline: Deadline::from_secs(5),
    }
}

#[tokio::test]
async fn probe_calls_host_report_capability() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&FakeHostReportPlugin)
        .await
        .unwrap();
    runtime.register_plugin(&ProbePlugin).await.unwrap();

    match runtime.invoke(probe_request()).await {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Data(value)) => {
            assert_eq!(value["os_name"], "Arch Linux");
            assert_eq!(value["kernel"], "6.12.0");
        }
        other => panic!("expected host report data, got {other:?}"),
    }
}

/// 提供方缺失时，能力调用以 `UnknownCapability` 失败，探针把它转成
/// `Unavailable` 错误而不是 panic —— 插件依赖写错不该让宿主崩。
#[tokio::test]
async fn probe_reports_missing_provider() {
    let runtime = ActionRuntime::default();
    runtime.register_plugin(&ProbePlugin).await.unwrap();

    match runtime.invoke(probe_request()).await {
        flick_domain::InvokeOutcome::Completed(ActionOutcome::Error(
            flick_domain::ActionError::Unavailable { reason },
        )) => {
            assert!(reason.contains(HOST_REPORT_CAPABILITY), "reason: {reason}");
        }
        other => panic!("expected Unavailable, got {other:?}"),
    }
}

#[tokio::test]
async fn probe_is_registered_as_builtin() {
    let runtime = ActionRuntime::default();
    flick_builtins::register_builtin(&runtime).await;

    assert!(
        runtime
            .registered_plugin_ids()
            .await
            .iter()
            .any(|id| id == PROBE_PLUGIN_ID)
    );
}
