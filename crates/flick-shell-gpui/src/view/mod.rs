//! 视图层根模块：动作定义 + 独立窗口视图。
//!
//! 搜索面板本体（`AppView`、结果区、附件 chip、面板专用控件）已迁到
//! [`crate::panel`]；独立 Surface 视图已迁到 `flick_plugin_ui_gpui::detached`。
//! 这里只保留跨窗口共用的动作（快捷键绑定）。

use gpui_kit::*;

/// 把宿主的 `Rc<dyn Fn>` 回调包成协议层 `SurfaceHost`（两个视图共用）。
pub(crate) use flick_plugin_ui_gpui::deferred_host;
pub mod footer;
/// 底栏三格的协议层写回宿主（内嵌面板与独立窗口共用）。
pub(crate) use flick_plugin_ui_gpui::footer_host;
pub(crate) use flick_plugin_ui_gpui::title_bar;

actions!(
    flick_shell,
    [
        HidePanel,
        SelectNext,
        SelectPrev,
        ToggleThemeAction,
        DetachSurface,
        CloseDetached,
        CloseHomeWindow
    ]
);
