//! 与 D-Bus 对象路径无关的规范化 Portal 类型。

use super::{
    ShortcutBinding, ShortcutError, toggle_search_shortcut_id,
};
use tokio::sync::mpsc;

/// Portal 快捷键会话的稳定宿主级标识。
///
/// 它刻意与 D-Bus 对象路径无关，因此没有任何路径跨越平台/客户端边界，
/// 也不会出现在适配器策略或诊断中。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortcutSessionId(u64);

impl ShortcutSessionId {
    /// 创建稳定的会话标识。主要用于宿主侧的假实现。
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// 从新打开的 Portal 快捷键会话中列出的绑定。
#[derive(Debug, Clone)]
pub struct ShortcutSession {
    pub id: ShortcutSessionId,
    pub bindings: Vec<ShortcutBinding>,
}

/// 由 Portal 客户端发出的规范化事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutEvent {
    /// 由所标识的 Portal 会话注册的快捷键被激活。
    Activated {
        session_id: ShortcutSessionId,
        shortcut_id: String,
        activation_token: Option<String>,
    },
    /// 所标识的 Portal 会话被桌面环境或 Portal 关闭。
    SessionClosed { session_id: ShortcutSessionId },
    /// Portal 传输层停止为所标识的会话投递事件。
    TransportError {
        session_id: ShortcutSessionId,
        message: String,
    },
}

/// 面向平台的 Portal 客户端。
///
/// 客户端持有特定于平台的会话对象。适配器只能看到规范化的绑定、错误、
/// 会话标识和事件，从而将 Portal 的实现细节排除在快捷键策略和诊断模型之外。
#[async_trait::async_trait]
pub trait ShortcutClient: Send + Sync {
    /// 创建会话并列出其已有的快捷键绑定。
    async fn open_session_and_list(&self) -> Result<ShortcutSession, ShortcutError>;

    /// 为已原子发布的会话启用转发，并返回转发被门控期间缓存的所有规范化事件。
    async fn activate_session_events(
        &self,
        session_id: ShortcutSessionId,
    ) -> Result<Vec<ShortcutEvent>, ShortcutError>;

    /// 对 toggle-search 快捷键执行唯一的一次显式绑定尝试。
    async fn bind_toggle_search(
        &self,
        preferred_trigger: &str,
    ) -> Result<Vec<ShortcutBinding>, ShortcutError>;

    /// 绑定一组快捷键。
    ///
    /// 默认实现只支持 toggle-search 单条（兼容旧客户端与其测试替身）；
    /// 真正的 ashpd 客户端会一次绑定全部条目。
    async fn bind_shortcuts(
        &self,
        specs: &[ShortcutBinding],
    ) -> Result<Vec<ShortcutBinding>, ShortcutError> {
        let preferred = specs
            .iter()
            .find(|spec| spec.id == toggle_search_shortcut_id())
            .map(|spec| spec.preferred_trigger.clone())
            .unwrap_or_default();
        self.bind_toggle_search(&preferred).await
    }

    /// 关闭当前活跃的平台会话（如果存在）。
    async fn close_session(&self);

    /// 返回提供规范化 Portal 事件的唯一接收端。
    ///
    /// 返回 `None` 表示客户端内部出现生命周期/编程错误。
    fn take_event_receiver(&self) -> Option<mpsc::UnboundedReceiver<ShortcutEvent>>;
}

/// 旧名兼容别名。
#[deprecated(note = "use ShortcutClient instead")]
pub use ShortcutClient as PortalClient;
#[deprecated(note = "use ShortcutEvent instead")]
pub use ShortcutEvent as PortalEvent;
#[deprecated(note = "use ShortcutSession instead")]
pub use ShortcutSession as PortalSession;
#[deprecated(note = "use ShortcutSessionId instead")]
pub use ShortcutSessionId as PortalSessionId;
