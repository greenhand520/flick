//! 插件作者侧的界面实现库。
//!
//! 插件要画一个 Surface，只需要实现 [`PluginUi`]：宿主按需调 `render`，插件在
//! 帧内自己维护状态。开窗、placement、底栏开关、与插件进程的往返都不在这里——
//! 那些属于 `flick-plugin-ui-gpui` 之上的宿主运行时（见设计 §2）。
//!
//! 依赖方向是「插件 → 本 crate → 协议 + gpui」，宿主不会反过来被插件的组件绑住。

pub mod adapter;
pub mod plugin_ui;

pub use adapter::{CommandFn, LocalHost, PluginSurfaceView};
pub use flick_plugin_protocol::SurfaceCommand;
pub use plugin_ui::{PluginUi, PluginUiContext};
