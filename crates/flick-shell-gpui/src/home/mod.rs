//! 主页窗口：纯状态/规则 + 窗口视图。
//!
//! 拆分约定：
//! - [`page`]：六页导航、HOME_* 尺寸常量与格式化纯函数（可单测，不依赖 gpui 控件）。
//! - [`state`]：[`HomeWindowState`] / [`HomeEvent`] / [`HomeEffect`] 事件规则。
//! - [`view`]：[`HomeWindowView`] 视图骨架（通道、主题、窗口控制）。
//! - [`widgets`]：主页专用控件与设置值转换等纯函数。
//! - [`window_view`] / [`shell_view`]：窗口根与导航骨架的 GPUI 渲染。
//! - [`overview`] / [`plugins`] / [`shortcuts`] / [`actions`] / [`preferences`] /
//!   [`about`]：六个页面的 GPUI 渲染。

pub(crate) mod about;
pub(crate) mod actions;
pub(crate) mod bounds;
pub(crate) mod overview;
pub(crate) mod page;
pub(crate) mod plugins;
pub(crate) mod preferences;
pub(crate) mod shell_view;
pub(crate) mod shortcuts;
pub(crate) mod state;
pub(crate) mod view;
pub(crate) mod widgets;
pub(crate) mod window_view;

pub(crate) use bounds::{HOME_WINDOW_MIN_HEIGHT, HOME_WINDOW_MIN_WIDTH, home_window_bounds};
pub(crate) use page::*;
pub(crate) use state::HomeEvent;
pub(crate) use view::HomeWindowView;

#[cfg(test)]
mod state_tests;
