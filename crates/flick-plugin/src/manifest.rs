//! 插件 manifest 的静态校验（纯函数，不涉及跨插件状态）。

use std::collections::HashSet;

use flick_domain::{ActionVisibility, PluginManifest, KEYWORDS_MAX, KEYWORDS_MIN};

use crate::contract::{ActionSpec, PluginRegistrationError};

/// 校验插件 manifest 与它的动作集是否合法。
///
/// 覆盖不依赖其它插件信息的规则：空 id、空 author、setting key 重复、
/// surface id 重复、无 Action、命名空间前缀、自依赖、依赖重复声明。
///
/// `ActionId` 冲突需要注册表状态，仍由 `ActionRegistry` 负责。
pub fn validate_manifest(
    manifest: &PluginManifest,
    actions: &[ActionSpec],
) -> Result<(), PluginRegistrationError> {
    if manifest.id.trim().is_empty() {
        return Err(PluginRegistrationError::InvalidManifest {
            reason: "empty plugin id".into(),
        });
    }
    if manifest.author.trim().is_empty() {
        return Err(PluginRegistrationError::InvalidManifest {
            reason: "empty plugin author".into(),
        });
    }
    // setting key 在同一插件内必须唯一。
    let mut seen_keys = HashSet::new();
    for setting in &manifest.settings {
        if !seen_keys.insert(setting.key.as_str()) {
            return Err(PluginRegistrationError::DuplicateSettingKey {
                key: setting.key.clone(),
            });
        }
    }
    if actions.is_empty() {
        return Err(PluginRegistrationError::NoActions);
    }
    // 动作关键词数量必须在 [min, KEYWORDS_MAX] 内。关键词只用于纯文本搜索召回，
    // 而 Internal 动作不参与召回，故允许其不带任何关键词；Public 动作仍需至少
    // KEYWORDS_MIN 个。
    for spec in actions {
        let n = spec.descriptor.keywords.len();
        let min = match spec.descriptor.visibility {
            ActionVisibility::Internal => 0,
            ActionVisibility::Public => KEYWORDS_MIN,
        };
        if n < min || n > KEYWORDS_MAX {
            return Err(PluginRegistrationError::InvalidManifest {
                reason: format!(
                    "action {} 声明了 {} 个关键词，超出范围 [{}, {}]",
                    spec.descriptor.id.as_str(),
                    n,
                    min,
                    KEYWORDS_MAX
                ),
            });
        }
    }
    // 插件关键词数量不得超过 KEYWORDS_MAX（允许为空）。
    if manifest.keywords.len() > KEYWORDS_MAX {
        return Err(PluginRegistrationError::InvalidManifest {
            reason: format!(
                "plugin {} 声明了 {} 个关键词，超过上限 {}",
                manifest.id,
                manifest.keywords.len(),
                KEYWORDS_MAX
            ),
        });
    }
    // 所有动作必须落在插件自己的命名空间下。
    let prefix = format!("{}.", manifest.id);
    for spec in actions {
        let action_id = spec.descriptor.id.as_str();
        // 动作 id 与插件 id 完全相同时必须先报这个更具体的错误：
        // 它同时也不满足 `plugin_id.` 前缀，若放到命名空间检查之后将永远不可达。
        if action_id == manifest.id {
            return Err(PluginRegistrationError::IdCollision {
                action_id: action_id.to_string(),
                plugin_id: Some(manifest.id.clone()),
            });
        }
        if !action_id.starts_with(&prefix) {
            return Err(PluginRegistrationError::NamespaceViolation {
                action_id: action_id.to_string(),
                plugin_id: manifest.id.clone(),
            });
        }
    }
    // 自依赖是纯粹的声明错误，没有合理解释空间。
    if manifest
        .plugin_dependencies
        .iter()
        .any(|dependency| dependency.plugin_id == manifest.id)
    {
        return Err(PluginRegistrationError::InvalidManifest {
            reason: "plugin depends on itself".into(),
        });
    }
    // 同一依赖被声明两次时「取哪一个 requirement」无法定义，
    // 会让解析结果依赖遍历顺序，因此直接拒绝。
    let mut seen_dependencies = HashSet::new();
    for dependency in &manifest.plugin_dependencies {
        if !seen_dependencies.insert(dependency.plugin_id.as_str()) {
            return Err(PluginRegistrationError::InvalidManifest {
                reason: "duplicate dependency".into(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{
        ActionDescriptor, ActionId, ConcurrencyPolicy, DependencyRequirement, PluginDependency,
        PluginKind, PluginProfile, PluginStartup,
    };
    use std::sync::Arc;

    /// 测试用的空操作处理器。
    struct NoopHandler;

    #[async_trait::async_trait]
    impl crate::ActionHandler for NoopHandler {
        async fn invoke(
            &self,
            _req: flick_domain::ActionRequest,
            _ctx: flick_domain::PluginContext,
        ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
            Ok(flick_domain::ActionOutcome::Data(serde_json::json!({})))
        }
    }

    /// 构造一个合法的插件 manifest，便于各用例只改关心的字段。
    fn manifest(id: &str) -> PluginManifest {
        PluginManifest {
            id: id.into(),
            name: "P".into(),
            author: "Flick".into(),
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
            capability_dependencies: vec![],
            startup: PluginStartup::default(),
        }
    }

    /// 构造一个属于给定插件的动作。
    fn spec(action_id: &str) -> ActionSpec {
        ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new(action_id).unwrap(),
                "T",
                vec!["x".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopHandler),
        }
    }

    #[test]
    fn empty_id_is_rejected() {
        let mut m = manifest("demo.plugin");
        m.id = "  ".into();
        match validate_manifest(&m, &[spec("demo.plugin.run")]).unwrap_err() {
            PluginRegistrationError::InvalidManifest { reason } => {
                assert!(reason.contains("empty plugin id"), "got {reason}")
            }
            e => panic!("expected invalid manifest, got {e:?}"),
        }
    }

    #[test]
    fn empty_author_is_rejected() {
        let mut m = manifest("demo.plugin");
        m.author = "   ".into();
        match validate_manifest(&m, &[spec("demo.plugin.run")]).unwrap_err() {
            PluginRegistrationError::InvalidManifest { reason } => {
                assert!(reason.contains("author"), "got {reason}")
            }
            e => panic!("expected invalid manifest, got {e:?}"),
        }
    }

    #[test]
    fn action_id_equal_to_plugin_id_is_rejected_before_namespace_check() {
        let err = validate_manifest(&manifest("demo.plugin"), &[spec("demo.plugin")]).unwrap_err();
        match err {
            PluginRegistrationError::IdCollision {
                action_id,
                plugin_id,
            } => {
                assert_eq!(action_id, "demo.plugin");
                assert_eq!(plugin_id.as_deref(), Some("demo.plugin"));
            }
            e => panic!("expected id collision, got {e:?}"),
        }
    }

    #[test]
    fn action_outside_namespace_is_rejected() {
        match validate_manifest(&manifest("demo.plugin"), &[spec("other.thing.run")]).unwrap_err() {
            PluginRegistrationError::NamespaceViolation {
                action_id,
                plugin_id,
            } => {
                assert_eq!(action_id, "other.thing.run");
                assert_eq!(plugin_id, "demo.plugin");
            }
            e => panic!("expected namespace violation, got {e:?}"),
        }
    }

    #[test]
    fn self_dependency_is_rejected() {
        let mut m = manifest("demo.plugin");
        m.plugin_dependencies = vec![PluginDependency {
            plugin_id: "demo.plugin".into(),
            requirement: DependencyRequirement::Required,
        }];
        match validate_manifest(&m, &[spec("demo.plugin.run")]).unwrap_err() {
            PluginRegistrationError::InvalidManifest { reason } => {
                assert!(reason.contains("itself"), "got {reason}")
            }
            e => panic!("expected invalid manifest, got {e:?}"),
        }
    }

    #[test]
    fn duplicate_dependency_is_rejected() {
        let mut m = manifest("demo.plugin");
        let dep = PluginDependency {
            plugin_id: "flick.builtin.apps".into(),
            requirement: DependencyRequirement::Required,
        };
        m.plugin_dependencies = vec![dep.clone(), dep];
        match validate_manifest(&m, &[spec("demo.plugin.run")]).unwrap_err() {
            PluginRegistrationError::InvalidManifest { reason } => {
                assert!(reason.contains("duplicate dependency"), "got {reason}")
            }
            e => panic!("expected invalid manifest, got {e:?}"),
        }
    }

    /// 构造一个带指定关键词列表的动作。
    fn spec_kw(action_id: &str, keywords: Vec<&str>) -> ActionSpec {
        ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new(action_id).unwrap(),
                "T",
                keywords.into_iter().map(String::from).collect(),
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(NoopHandler),
        }
    }

    #[test]
    fn six_action_keywords_rejected() {
        let m = manifest("demo.plugin");
        let a = spec_kw("demo.plugin.run", vec!["a", "b", "c", "d", "e", "f"]);
        let err = validate_manifest(&m, &[a]).expect_err("6 个动作关键词应拒绝");
        assert!(matches!(
            err,
            PluginRegistrationError::InvalidManifest { .. }
        ));
    }

    #[test]
    fn five_action_keywords_allowed() {
        let m = manifest("demo.plugin");
        let a = spec_kw("demo.plugin.run", vec!["a", "b", "c", "d", "e"]);
        validate_manifest(&m, &[a]).expect("5 个应通过");
    }

    #[test]
    fn zero_action_keywords_rejected() {
        let m = manifest("demo.plugin");
        // 默认 visibility = Public：仍必须至少 1 个关键词。
        let a = spec_kw("demo.plugin.run", vec![]);
        let err = validate_manifest(&m, &[a]).expect_err("0 个动作关键词应拒绝");
        assert!(matches!(
            err,
            PluginRegistrationError::InvalidManifest { .. }
        ));
    }

    #[test]
    fn internal_action_without_keywords_allowed() {
        let m = manifest("demo.plugin");
        let mut a = spec_kw("demo.plugin.run", vec![]);
        a.descriptor.visibility = ActionVisibility::Internal;
        validate_manifest(&m, &[a]).expect("Internal 动作应允许无关键词");
    }

    #[test]
    fn six_plugin_keywords_rejected() {
        let mut m = manifest("demo.plugin");
        m.keywords = vec!["a", "b", "c", "d", "e", "f"]
            .into_iter()
            .map(String::from)
            .collect();
        let err = validate_manifest(&m, &[spec("demo.plugin.run")]).expect_err("6 个插件关键词应拒绝");
        assert!(matches!(
            err,
            PluginRegistrationError::InvalidManifest { .. }
        ));
    }

    #[test]
    fn zero_plugin_keywords_allowed() {
        let m = manifest("demo.plugin"); // keywords 默认为空
        validate_manifest(&m, &[spec("demo.plugin.run")]).expect("0 个插件关键词应通过");
    }
}
