//! 插件注册 —— 「把插件登记进运行时」的逻辑都收在这里。
//!
//! 原先这部分逻辑散得到处都是：`flick-daemon` 的 bootstrap 负责扫描与注册
//! 进程外插件，[`crate::runtime::ActionRuntime`] 上挂着各注册入口，
//! [`crate::registry::ActionRegistry`] 里还有一份写入侧实现。现在按插件形态
//! 分两份，不再一股脑写在一起：
//!
//! * [`builtin`] —— 进程内（`BuiltInRust`）插件的注册；
//! * [`sub_process`] —— 进程外插件的注册：安装布局、清单扫描、
//!   远端动作转发。
//!
//! 本文件只留两种形态共用的部分：单动作挂载与注册编排骨架。
//! 注册表本身（[`crate::registry`]）只做查询、搜索与依赖解析。

pub mod builtin;
pub mod sub_process;

use std::collections::HashSet;
use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, PluginKind, PluginManifest, SettingDecl, SettingKind, SettingValue,
};
use flick_plugin::{ActionHandler, Plugin, PluginRegistrationError, validate_manifest};

use crate::registry::{ActionRegistry, Entry, provider_enabled_key};
use crate::runtime::ActionRuntime;

impl ActionRuntime {
    /// 将一个动作挂到指定插件下（测试与嵌入场景用）。
    ///
    /// 所有动作都必须归属插件；若该插件尚未注册，会创建一个最小的
    /// manifest。生产代码应优先使用 [`Self::register_plugin`]。
    pub async fn register_action(
        &self,
        plugin_id: impl Into<String>,
        descriptor: ActionDescriptor,
        handler: Arc<dyn ActionHandler>,
    ) {
        let mut reg = self.registry.write().await;
        reg.register_action(plugin_id.into(), descriptor, handler);
        // 与 `register_plugin` 保持一致：快照是读侧视图，写完必须重建，
        // 否则主页与 `doctor` 看不到通过此路径注册的动作。
        self.refresh_plugins_snapshot(&reg);
    }

    /// 各注册入口的公共骨架：持注册表写锁执行 `register`、刷新读侧
    /// 快照、按结果记账（成功清失败记录，失败上报
    /// [`flick_plugin::PluginRegistrationFailure`]），最后原样返回注册结果。
    pub(crate) async fn register_and_record<F>(
        &self,
        manifest: &flick_domain::PluginManifest,
        register: F,
    ) -> Result<(), PluginRegistrationError>
    where
        F: FnOnce(&mut ActionRegistry) -> Result<(), PluginRegistrationError>,
    {
        let result = {
            let mut registry = self.registry.write().await;
            let result = register(&mut *registry);
            self.refresh_plugins_snapshot(&registry);
            result
        };
        match &result {
            Ok(()) => self.clear_registration_failures(&manifest.id),
            Err(error) => {
                self.report_registration_failure(&manifest.id, &manifest.name, error);
            }
        }
        result
    }
}

impl ActionRegistry {
    /// 将一个动作挂到指定插件下（测试与嵌入场景用）。
    ///
    /// 若该插件尚未通过 [`Self::register_plugin`] 注册，会创建一个最小的
    /// manifest，保证动作始终有插件归属。已存在相同 [`flick_domain::ActionId`] 时替换。
    pub fn register_action(
        &mut self,
        plugin_id: String,
        descriptor: ActionDescriptor,
        handler: Arc<dyn ActionHandler>,
    ) {
        if self.plugins.get(&plugin_id).is_none() {
            self.plugins.insert(minimal_manifest(&plugin_id));
        }
        let id = descriptor.id.clone();
        self.actions.insert(
            id,
            Entry {
                descriptor,
                handler,
                plugin_id,
                remote: false,
            },
        );
    }

    /// 注册插件的完整入口：动作、能力与动态搜索来源都从 `plugin` 自身取
    /// （[`Plugin::search_providers`] / [`Plugin::capabilities`]），`kind` 由
    /// 调用方按插件形态标记（内置 `BuiltInRust` / 桥接 `ExtRust` / 进程外
    /// `SubProcess` 等）。
    pub fn register_plugin_with_kind(
        &mut self,
        plugin: &dyn Plugin,
        kind: PluginKind,
    ) -> Result<(), PluginRegistrationError> {
        let providers = plugin.search_providers().unwrap_or_default();
        let mut manifest = plugin.manifest();
        // 内置插件统一标记为 `BuiltInRust`，外部插件由宿主强制标记为 `ExtRust`。
        manifest.kind = kind;
        let lifecycle = plugin.lifecycle();
        let actions = self.actions_for(plugin, &manifest.actions);

        // 为每个 provider 注入一条启用的设置声明（供设置页展示与 ConfigSnapshot 读取）。
        for provider in &providers {
            let desc = provider.descriptor();
            let key = provider_enabled_key(&desc.id);
            if !manifest.settings.iter().any(|d| d.key == key) {
                manifest.settings.push(SettingDecl {
                    key,
                    renamed_from: None,
                    label: format!("启用 {}", desc.title),
                    description: "关闭后该搜索来源不再参与搜索。".to_string(),
                    kind: SettingKind::Bool,
                    default: Some(SettingValue::Bool(desc.enabled_by_default)),
                    secret: false,
                    unit: None,
                });
            }
        }

        // 1. 纯静态校验（不依赖其它插件信息）。
        validate_manifest(&manifest, &actions)?;
        // 2. 插件 id 必须全局唯一。同名插件静默覆盖会让先前注册的 Action
        //    继续指向新的 manifest，产生难以解释的半覆盖状态。
        if self.plugins.get(&manifest.id).is_some() {
            return Err(PluginRegistrationError::PluginIdCollision {
                plugin_id: manifest.id.clone(),
            });
        }
        // 3. 需要注册表状态的规则：ActionId 冲突。
        for spec in &actions {
            if self.actions.contains_key(&spec.descriptor.id) {
                return Err(PluginRegistrationError::IdCollision {
                    action_id: spec.descriptor.id.as_str().to_string(),
                    plugin_id: None,
                });
            }
        }
        // 3. Provider 预检：id 全局唯一。任何一个冲突都整体拒绝，避免半注册状态；
        //    同一插件在同一次返回里重复声明也算冲突。
        let mut seen_provider_ids: HashSet<&str> = HashSet::new();
        for provider in &providers {
            let provider_id = provider.descriptor().id.as_str();
            if self.providers.contains(provider_id) || !seen_provider_ids.insert(provider_id) {
                return Err(PluginRegistrationError::InvalidManifest {
                    reason: format!("provider id already registered: {provider_id}"),
                });
            }
        }
        // 4. Provider 落盘。归属取自 manifest.id：这是宿主唯一一次信任插件自述的归属。
        //    放在写 entries 之前，保证它是最后一个可能失败的步骤。
        for provider in providers {
            self.providers
                .register(&manifest.id, provider)
                .map_err(|reason| PluginRegistrationError::InvalidManifest { reason })?;
        }
        // 5. 全量校验通过，写入。
        for spec in actions {
            self.actions.insert(
                spec.descriptor.id.clone(),
                Entry {
                    descriptor: spec.descriptor,
                    handler: spec.handler,
                    plugin_id: manifest.id.clone(),
                    remote: spec.remote,
                },
            );
        }
        if let Some(lifecycle) = lifecycle {
            self.lifecycles.insert(manifest.id.clone(), lifecycle);
        }
        for capability in plugin.capabilities().unwrap_or_default() {
            self.capabilities.insert(
                capability.descriptor.id.clone(),
                crate::registry::CapabilityEntry {
                    descriptor: capability.descriptor,
                    provider_plugin_id: manifest.id.clone(),
                    handler: capability.handler,
                },
            );
        }
        self.plugins.insert(manifest);
        Ok(())
    }
}

/// `register_action` 用的最小 manifest：只保证动作有插件归属。
fn minimal_manifest(plugin_id: &str) -> PluginManifest {
    PluginManifest {
        version: "0.0.0".into(),
        ..PluginManifest::minimal(plugin_id)
    }
}
