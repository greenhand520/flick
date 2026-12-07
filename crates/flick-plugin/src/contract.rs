//! 插件契约层：Plugin / ActionSpec / 生命周期 / 注册与运行错误。
//!
//! 这一层只描述「插件作者需要实现什么」，不含任何运行时状态，
//! 因此不依赖 tokio。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use flick_domain::settings::ConfigSnapshot;
use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionInput, ActionOutcome, ActionRequest,
    ExecutionEventKind, PluginContext, PluginManifest, SearchProvider, SurfaceSessionId,
};

/// 每个注册的 Action 所实现的 trait。
///
/// 实现者接收一个 [`ActionRequest`] 和一个 [`PluginContext`]
/// （其中携带一个 `CancellationToken`），并返回一个
/// [`ActionOutcome`]。
///
/// 运行时使用 `tokio::select!` 让处理器与请求截止时间
/// 和外部取消进行竞速，因此处理器应在长时间运行的工作中
/// 协作式地检查取消令牌。
#[async_trait]
pub trait ActionHandler: Send + Sync {
    /// 执行 `request` 所描述的动作。
    ///
    /// `ctx` 提供一个 `CancellationToken`，处理器应在长时间运行
    /// 的工作中轮询它，以便外部取消能够及时
    /// 得到响应。
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError>;

    /// 用户对 Execution 项的操作；默认 no-op。
    ///
    /// `input` 是产生该 Execution 项的那次查询的输入（可能带文件/图片附件），
    /// 供处理器把「激活的是哪个文件」等信息用于实际动作。
    async fn execution_event(
        &self,
        _parent_action_id: &ActionId,
        _item_id: &str,
        _event: ExecutionEventKind,
        _input: &ActionInput,
        _ctx: PluginContext,
    ) -> Result<Option<ActionOutcome>, ActionError> {
        Ok(None)
    }
}

/// 宿主向运行时提供"插件设置"的抽象。
///
/// 本 crate 是纯契约层、**不依赖 tokio**，因此订阅用"回调注册"而不是
/// watch channel：真正的 `watch::Receiver` 由 `flick-runtime` 在回调之上实现。
///
/// 实现者（`flick-daemon` 的 `SettingsAdapter`）必须：
/// - `snapshot` 返回该插件命名空间的当前值（已合并声明默认值，**不含 secret**）；
/// - `subscribe` 在该命名空间 revision 变化时，用新快照调用 `listener`。
pub trait SettingsProvider: Send + Sync {
    /// 解析某插件的当前设置快照。
    fn snapshot(&self, plugin_id: &str) -> ConfigSnapshot;

    /// 注册一个变更监听器（同一插件可有多个订阅者）。
    fn subscribe(&self, plugin_id: &str, listener: Arc<dyn Fn(ConfigSnapshot) + Send + Sync>);
}

/// 一个动作 = 描述符 + 执行体。
pub struct ActionSpec {
    pub descriptor: ActionDescriptor,
    pub handler: Arc<dyn ActionHandler>,
}

/// 插件可提供 UI 的工厂（Plan 2 填充；本步为占位 trait，保证签名稳定）。
pub trait PluginUiFactory: Send + Sync {}

/// 一个能力声明与执行处理器的组合（由插件在 `Plugin::capabilities` 返回）。
pub struct CapabilitySpec {
    /// 能力声明。
    pub descriptor: flick_domain::CapabilityDescriptor,
    /// 执行处理器。
    pub handler: Arc<dyn CapabilityHandler>,
}

/// 插件能力（Capability）的执行入口（Phase 5）。
#[async_trait]
pub trait CapabilityHandler: Send + Sync {
    /// 执行一次能力调用。
    async fn invoke(
        &self,
        request: flick_domain::CapabilityRequest,
        ctx: PluginContext,
    ) -> Result<flick_domain::CapabilityResponse, flick_domain::CapabilityError>;
}

/// 单个 Surface 交互会话的元数据。
#[derive(Debug, Clone)]
pub struct SurfaceSession {
    pub id: SurfaceSessionId,
    pub plugin_id: String,
    pub surface_id: String,
    /// 打开时由调用方传入的参数（如插件页的 `plugin_id`）。
    pub params: std::collections::BTreeMap<String, String>,
    /// 来源 Surface 所属插件 id；顶层打开时为 `None`。
    pub from_plugin_id: Option<String>,
    /// 来源 Surface id；顶层打开时为 `None`。
    pub from_surface_id: Option<String>,
}

impl SurfaceSession {
    /// 读取一个打开参数。
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(String::as_str)
    }

    /// 返回来源 Surface 的 `(插件 id, surface id)`。
    ///
    /// 只有两个字段都存在时才返回 `Some`，避免插件拿到半截来源信息。
    pub fn from_surface(&self) -> Option<(&str, &str)> {
        match (&self.from_plugin_id, &self.from_surface_id) {
            (Some(plugin_id), Some(surface_id)) => Some((plugin_id, surface_id)),
            _ => None,
        }
    }
}

/// 可选的生命周期钩子；未提供时视为 Resident（静态在进程内）。
#[async_trait]
pub trait PluginLifecycle: Send + Sync {
    /// 激活插件；`ctx` 携带该插件命名空间在激活时刻的设置快照。
    async fn activate(&self, ctx: PluginContext) -> Result<(), PluginRuntimeError>;
    async fn deactivate(&self) -> Result<(), PluginRuntimeError>;
    /// 该插件命名空间的设置发生变更。
    ///
    /// 只是提示：`ActionHandler` 与 `SearchProvider` 每次调用仍会拿到权威快照，
    /// 插件可以完全忽略它；需要预热索引、重建连接时在这里做。
    async fn on_settings_changed(
        &self,
        _settings: ConfigSnapshot,
    ) -> Result<(), PluginRuntimeError> {
        Ok(())
    }
    fn idle_timeout(&self) -> Option<Duration> {
        None
    }
}

/// 插件 = manifest（元数据）+ actions（动作集）+ 可选的搜索来源/能力。
///
/// # Surface 的原生注册模型
///
/// 插件契约层不再声明 Surface 内容树，也不再提供声明式渲染处理器。
/// 原生自绘 Surface 的工厂由桥接 crate / 宿主在 `flick-ui` 的
/// `NativeSurfaceRegistry` 中按 `(plugin_id, surface_id)` 注册；宿主只保存
/// 原生工厂与元数据，运行时通过 `open_surface_from` 创建会话。
/// 这样 UI 依赖只落在桥接层，契约层保持干净。
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;
    fn actions(&self) -> Vec<ActionSpec>;
    /// 返回插件生命周期句柄，供运行时在启动时统一激活。
    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> {
        None
    }
    fn ui(&self) -> Option<&dyn PluginUiFactory> {
        None
    }

    /// 该插件提供的能力（Phase 5）；默认无。
    fn capabilities(&self) -> Vec<CapabilitySpec> {
        Vec::new()
    }

    /// 该插件提供的动态搜索来源；默认无。
    ///
    /// 返回的实例会被宿主**长期持有**（注册后直到插件被注销），因此实现方必须
    /// 返回无副作用的稳定实例：不要在方法里做 I/O、读配置、扫描目录或启动后台任务。
    /// 真正的一次性初始化应放在 [`PluginLifecycle::activate`] 里——`register_plugin`
    /// 持有注册表写锁，慢初始化会拖住整个启动。
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginRegistrationError {
    InvalidManifest {
        reason: String,
    },
    NoActions,
    IdCollision {
        action_id: String,
        /// `Some` 表示动作 id 与插件 id 完全相同（属于更具体的声明错误）。
        plugin_id: Option<String>,
    },
    /// 已有同 id 的插件注册过；注册表拒绝静默覆盖同名插件。
    PluginIdCollision {
        /// 发生冲突的插件 id。
        plugin_id: String,
    },
    NamespaceViolation {
        action_id: String,
        plugin_id: String,
    },
    DuplicateSettingKey {
        key: String,
    },
    SurfaceIdCollision {
        surface_id: String,
    },
    DependencyMissing {
        plugin_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginRuntimeError {
    NotActivated,
    ActivationFailed { reason: String },
    DeactivationFailed { reason: String },
    ResourceUnavailable { resource: String },
    UnsupportedInput { input_type: String },
    DependencyUnavailable { plugin_id: String },
    HandlerPanicked,
    DeadlineExceeded,
    Cancelled,
}

#[cfg(test)]
mod settings_provider_tests {
    use super::SettingsProvider;
    use flick_domain::settings::ConfigSnapshot;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FixedProvider {
        listeners: AtomicUsize,
    }

    impl SettingsProvider for FixedProvider {
        fn snapshot(&self, plugin_id: &str) -> ConfigSnapshot {
            ConfigSnapshot {
                namespace: plugin_id.to_string(),
                revision: 3,
                ..Default::default()
            }
        }

        fn subscribe(
            &self,
            _plugin_id: &str,
            _listener: Arc<dyn Fn(ConfigSnapshot) + Send + Sync>,
        ) {
            self.listeners.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn provider_is_object_safe_and_reports_snapshot() {
        let provider: Arc<dyn SettingsProvider> = Arc::new(FixedProvider {
            listeners: AtomicUsize::new(0),
        });
        assert_eq!(provider.snapshot("flick.demo").revision(), 3);
        provider.subscribe("flick.demo", Arc::new(|_| {}));
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    #[test]
    fn surface_session_exposes_origin_pair() {
        let session = SurfaceSession {
            id: SurfaceSessionId::new(),
            plugin_id: "demo.plugin".to_string(),
            surface_id: "detail".to_string(),
            params: std::collections::BTreeMap::new(),
            from_plugin_id: Some("demo.plugin".to_string()),
            from_surface_id: Some("info".to_string()),
        };
        assert_eq!(session.from_surface(), Some(("demo.plugin", "info")));
    }

    #[test]
    fn surface_session_without_origin_returns_none() {
        let session = SurfaceSession {
            id: SurfaceSessionId::new(),
            plugin_id: "demo.plugin".to_string(),
            surface_id: "info".to_string(),
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
        };
        assert_eq!(session.from_surface(), None);
    }
}
