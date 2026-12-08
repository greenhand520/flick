//! ashpd 实现及其内部会话状态。规范化类型见 [`flick_platform::shortcut::client`]。

mod ashpd;
mod listen;
mod mapping;
mod state;

pub use ashpd::AshpdPortalClient;
