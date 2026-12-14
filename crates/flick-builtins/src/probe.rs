//! 能力探针内置插件 —— 专门用于验证插件间能力调用的最小实现。
//!
//! 它调用主机信息插件提供的 `com.flick.host_info.system_report` 能力，
//! 把拿到的 JSON 原样作为动作结果返回。因为不打开任何界面，既方便在
//! `flick invoke --data-only` 里断言，也方便以后把各种能力逐个挂进来做
//! 回归（新增一个探针动作即可）。
//!
//! 依赖声明是硬要求：宿主按 manifest 的 `capability_dependencies` 门禁，
//! 未声明就调用会被拒成 `NotDeclared`，所以这里的声明与动作本身同样重要。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, CapabilityDependency,
    CapabilityId, CapabilityVersion, ConcurrencyPolicy, DependencyRequirement, InputType,
    PluginContext, PluginKind, PluginManifest, PluginProfile,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};

/// 插件 id。
pub const PROBE_PLUGIN_ID: &str = "flick.builtin.probe";

/// 主机信息探针动作 id。
pub const PROBE_HOST_REPORT_ACTION_ID: &str = "flick.builtin.probe.host_report";

/// 探针依赖的能力：主机信息插件的只读快照。
pub const HOST_REPORT_CAPABILITY: &str = "com.flick.host_info.system_report";

/// 动作处理器：调用主机信息能力，把结果作为动作数据返回。
pub struct HostReportProbe;

#[async_trait::async_trait]
impl ActionHandler for HostReportProbe {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        if !matches!(request.input.kind, InputType::None) {
            return Err(ActionError::InvalidInput {
                message: "probe action does not accept input".into(),
            });
        }
        let Some(invoker) = ctx.capability_invoker() else {
            return Err(ActionError::Unavailable {
                reason: "宿主未注入能力调用器".into(),
            });
        };
        match invoker
            .invoke(
                CapabilityId::from_static(HOST_REPORT_CAPABILITY),
                flick_domain::ActionInput::none(),
            )
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(error) => Err(ActionError::Unavailable {
                reason: error.to_string(),
            }),
        }
    }
}

/// 探针动作描述符。
pub fn host_report_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(PROBE_HOST_REPORT_ACTION_ID),
        "主机信息（能力探针）",
        vec![
            "probe".into(),
            "capability".into(),
            "能力".into(),
            "探针".into(),
            "主机".into(),
        ],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.input_matchers = Vec::new();
    descriptor
}

/// 探针插件。
pub struct ProbePlugin;

impl Plugin for ProbePlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PROBE_PLUGIN_ID.into(),
            name: "能力探针".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["probe".into(), "capability".into(), "探针".into()],
            profile: PluginProfile {
                description: "验证插件间能力调用：读取主机信息并原样返回 JSON。".into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
            capability_dependencies: vec![CapabilityDependency {
                id: CapabilityId::from_static(HOST_REPORT_CAPABILITY),
                requirement: DependencyRequirement::Required,
                version: Some(CapabilityVersion { major: 1 }),
            }],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            remote: false,
            descriptor: host_report_descriptor(),
            handler: Arc::new(HostReportProbe),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_declares_host_report_dependency() {
        let manifest = ProbePlugin.manifest();
        assert_eq!(manifest.id, PROBE_PLUGIN_ID);
        assert_eq!(manifest.capability_dependencies.len(), 1);
        let dependency = &manifest.capability_dependencies[0];
        assert_eq!(dependency.id.as_str(), HOST_REPORT_CAPABILITY);
        assert_eq!(dependency.requirement, DependencyRequirement::Required);
        assert_eq!(dependency.version, Some(CapabilityVersion { major: 1 }));
    }

    #[test]
    fn probe_action_is_not_input_driven() {
        let descriptor = host_report_descriptor();
        assert!(descriptor.input_matchers.is_empty());
        assert!(descriptor.id.as_str().starts_with(PROBE_PLUGIN_ID));
    }
}
