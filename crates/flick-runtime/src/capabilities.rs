//! Capability 调用 —— 宿主为插件解析「能力」的执行侧。
//!
//! 这里集中能力调用的全部逻辑：[`CapabilityKernel::resolve`] 的门禁链
//! （深度上限 → 能力存在 → 依赖声明 → 主版本兼容 → `plugin_callable` →
//! 提供方可用 → 超时执行）、提供方上下文构造（[`CapabilityKernel::context_for`]）
//! 以及绑定到调用方插件的 [`RuntimeCapabilityInvoker`]（插件经
//! [`PluginContext::capability_invoker`] 拿到的就是它）。
//!
//! 与动作调用（[`crate::actions`]）、Surface 打开（[`crate::surface`]）、
//! 搜索 Provider 执行（[`crate::search_providers`]）互不引用；只有动作调用侧
//! 借 [`CapabilityKernel::context_for`] 构造带能力调用器的插件上下文，
//! 各侧由 [`crate::ActionRuntime`] 契合。

use crate::registry::ActionRegistry;
use flick_domain::settings::SettingSecretReader;
use flick_domain::{PluginContext, PluginPaths, PluginPlatform};
use flick_plugin::SettingsProvider;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// 把 tokio 的取消令牌适配为领域层的取消句柄。
struct TokioCancellation(CancellationToken);

#[async_trait::async_trait]
impl flick_domain::Cancellation for TokioCancellation {
    fn cancel(&self) {
        self.0.cancel();
    }

    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    async fn cancelled(&self) {
        self.0.cancelled().await;
    }
}

/// 单次能力调用链的最大嵌套层数。
///
/// 能力调用是同步 `await` 的，递归会直接吃光线程栈；正常组合（A 用 B、
/// B 用 C）远小于此，超出即视为插件写出了递归。
pub const MAX_CAPABILITY_DEPTH: u32 = 8;

/// 能力解析所需的运行时快照。
///
/// 与 [`crate::actions::InvocationCore`] 同源：都是把 `Arc` 字段克隆出来，
/// 让解析能离开调用入口进入任意任务，并在提供方的 handler 里继续注入调用器。
#[derive(Clone)]
pub(crate) struct CapabilityKernel {
    /// 动作与能力注册表。
    registry: Arc<RwLock<ActionRegistry>>,
    /// 设置快照提供者。
    settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
    /// secret 读取器。
    secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
    /// 插件目录提供者。
    paths: Arc<dyn PluginPaths>,
    /// 宿主当前主题快照。
    theme: flick_domain::ThemeMode,
    /// 插件数据存储快照。
    plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
    /// 宿主平台能力快照。
    platform: Option<Arc<dyn PluginPlatform>>,
}

/// 绑定到某个调用方插件的能力调用器。
///
/// 插件只能表达「调用哪个能力、传什么输入」；调用方身份与已用深度都由
/// 宿主持有，插件无法伪造成别的插件去绕过依赖声明。
struct RuntimeCapabilityInvoker {
    kernel: CapabilityKernel,
    /// 调用方插件 id。
    caller: String,
    /// 当前已用的调用层数。
    depth: u32,
}

impl CapabilityKernel {
    /// 从共享状态克隆出一份能力解析快照。
    ///
    /// `theme`/`plugin_data`/`platform` 传当前值快照（与动作调用侧
    /// 取快照的时机一致）；`registry`/`settings`/`secrets`/`paths`
    /// 是共享句柄，随运行时变更保持最新。
    pub(crate) fn new(
        registry: Arc<RwLock<ActionRegistry>>,
        settings: Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>,
        secrets: Arc<std::sync::RwLock<Option<Arc<dyn SettingSecretReader>>>>,
        paths: Arc<dyn PluginPaths>,
        theme: flick_domain::ThemeMode,
        plugin_data: Option<Arc<dyn flick_domain::plugin_data::PluginDataStore>>,
        platform: Option<Arc<dyn PluginPlatform>>,
    ) -> Self {
        Self {
            registry,
            settings,
            secrets,
            paths,
            theme,
            plugin_data,
            platform,
        }
    }

    /// 构造插件上下文：注入设置快照、secret、主题、数据存储与调用器。
    ///
    /// `depth` 是当前上下文已用的能力调用层数：动作入口为 0，提供方 handler
    /// 内为调用方深度 + 1。
    pub(crate) fn context_for(
        &self,
        cancellation: CancellationToken,
        plugin_id: &str,
        depth: u32,
    ) -> PluginContext {
        let settings = crate::settings::snapshot_for(&self.settings, plugin_id);
        let mut context = PluginContext::new(
            Arc::new(TokioCancellation(cancellation)),
            settings,
            plugin_id,
            Arc::clone(&self.paths),
        )
        .with_secrets(self.secrets.read().unwrap().clone())
        .with_theme(self.theme)
        .with_capability_invoker(Some(Arc::new(RuntimeCapabilityInvoker {
            kernel: self.clone(),
            caller: plugin_id.to_string(),
            depth,
        })));
        if let Some(data) = self.plugin_data.clone() {
            context = context.with_data(data);
        }
        if let Some(platform) = self.platform.clone() {
            context = context.with_platform(Some(platform));
        }
        context
    }

    /// 门禁 + 超时执行一次能力调用。
    ///
    /// 门禁顺序：已用深度 → 能力存在 → 调用方已声明依赖 → 主版本兼容
    /// → `plugin_callable` → 提供方可用 → 超时执行。执行上下文以**提供方**
    /// 身份构造，因此提供方读到的是自己的设置、secret 与数据目录。
    pub(crate) async fn resolve(
        &self,
        caller_plugin_id: &str,
        request: &flick_domain::CapabilityRequest,
        depth: u32,
    ) -> Result<flick_domain::CapabilityResponse, flick_domain::CapabilityError> {
        use flick_domain::CapabilityError;
        if depth > MAX_CAPABILITY_DEPTH {
            return Err(CapabilityError::DepthExceeded { depth });
        }
        let entry = {
            let registry = self.registry.read().await;
            let entry = registry
                .capability(&request.capability)
                .cloned()
                .ok_or_else(|| CapabilityError::UnknownCapability {
                    id: request.capability.to_string(),
                })?;
            let declared = registry.capability_dependency(caller_plugin_id, &request.capability);
            if declared.is_none() {
                return Err(CapabilityError::NotDeclared {
                    caller: caller_plugin_id.to_string(),
                    capability: request.capability.to_string(),
                });
            }
            if let Some(required) = declared.and_then(|dependency| dependency.version) {
                if !required.is_compatible_with(entry.descriptor.version) {
                    return Err(CapabilityError::VersionMismatch {
                        id: request.capability.to_string(),
                        requested: required.major,
                        provided: entry.descriptor.version.major,
                    });
                }
            }
            if !entry.descriptor.plugin_callable {
                return Err(CapabilityError::NotCallable {
                    id: request.capability.to_string(),
                });
            }
            if registry.is_unavailable(&entry.provider_plugin_id) {
                return Err(CapabilityError::ProviderUnavailable {
                    plugin_id: entry.provider_plugin_id.clone(),
                });
            }
            entry
        };
        let provider_id = entry.provider_plugin_id.clone();
        let ctx = self.context_for(CancellationToken::new(), &provider_id, depth + 1);
        match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            entry.handler.invoke(request.clone(), ctx),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(CapabilityError::TimedOut {
                id: request.capability.to_string(),
            }),
        }
    }
}

#[async_trait::async_trait]
impl flick_domain::CapabilityInvoker for RuntimeCapabilityInvoker {
    async fn invoke(
        &self,
        capability: flick_domain::CapabilityId,
        input: flick_domain::ActionInput,
    ) -> Result<flick_domain::ActionOutcome, flick_domain::CapabilityError> {
        let request = flick_domain::CapabilityRequest { capability, input };
        let response = self.kernel.resolve(&self.caller, &request, self.depth).await?;
        Ok(response.output)
    }
}
