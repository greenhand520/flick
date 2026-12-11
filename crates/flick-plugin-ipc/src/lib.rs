//! 插件进程与宿主之间的线协议与连接。
//!
//! 分两层：
//! - [`message`]：纯数据——两个方向的枚举、底栏三格的身份、错误类型。
//! - [`connection`]：把 socket 包成「按类型收发帧」的双向流。
//!
//! 这一层**不依赖 gpui**：插件进程可以只链接协议与界面库中的后者之一，
//! 不必为了通信把宿主的 UI 栈拖进来。

pub mod connection;
pub mod message;
pub mod supervisor;

pub use connection::Connection;
pub use message::{FooterSlotKind, HostMessage, PluginMessage, PluginRequest, WireError};
pub use supervisor::{PluginSupervisor, PluginWindowReply, SpawnSpec, socket_path};
