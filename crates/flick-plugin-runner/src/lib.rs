//! 插件进程运行时：连宿主、处理消息、管理会话。
//!
//! 进程内插件由宿主直接调用；进程外插件是一个独立进程，只能通过一条 Unix
//! socket 与宿主说话。这个 crate 把「插件进程」那一半补上：谁去连、收到消息
//! 怎么处理、窗口级的宿主能力走哪条通道。

pub mod entry;
pub mod ipc_host;
pub mod ipc_ui_host;
pub mod runner;
pub mod ui_loop;
pub mod window;

pub use entry::{Plugin, Prepared, greeting_of, prepare, run};
pub use ipc_host::IpcSurfaceHost;
pub use runner::{PluginRunner, PluginSession};
pub use ui_loop::{OpenRequest, UiLoop, WindowRequest};
pub use window::{
    PluginWindowContext, UiBridge, command_to_message, serve, socket_from_args, spawn_transport,
};
