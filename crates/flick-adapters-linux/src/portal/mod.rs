//! Portal GlobalShortcuts 生命周期策略。
//!
//! 本模块负责状态转换、取消和恢复策略。[`PortalClient`] 负责持有特定于平台的
//! Portal/D-Bus 对象，并且只向本适配器报告规范化后的绑定、错误和事件。
//!
//! 文件布局：
//! - [`intent`]：UI 意图转发 trait。
//! - [`state`]：适配器内部状态与测试事件投影。
//! - [`adapter`]：[`PortalShortcutAdapter`] 构造、绑定与关闭等公开 API。
//! - [`session`]：会话与事件消费者生命周期。
//! - [`events`]：Portal 事件分发。
//! - [`recovery`]：自动恢复与退避调度。
//! - [`client`]：未接入 ashpd 时的占位客户端。
//! - [`tests`]：单元测试。

mod adapter;
mod client;
mod events;
mod intent;
mod recovery;
mod session;
mod state;
#[cfg(test)]
mod tests;

pub use adapter::PortalShortcutAdapter;
pub use intent::IntentSink;
