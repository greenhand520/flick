//! Portal 生命周期策略与平台客户端之间的类型化边界。
//!
//! 规范化类型与 [`PortalClient`] trait 见 [`types`]；
//! ashpd 实现见 [`ashpd`]；事件转发见 [`listen`]；
//! 绑定/错误映射见 [`mapping`]；会话状态与关闭辅助见 [`state`]。

mod ashpd;
mod listen;
mod mapping;
mod state;
mod types;

pub use ashpd::AshpdPortalClient;
pub use types::{PortalClient, PortalEvent, PortalSession, PortalSessionId};
