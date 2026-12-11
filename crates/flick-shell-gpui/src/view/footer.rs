//! 底栏三格的渲染（实现在 `flick-plugin-ui-gpui`）。
//!
//! 保留这个模块只为让 shell 内部照旧 `crate::view::footer::render_footer(...)`：
//! 渲染代码本身与插件 UI 共用的那一份都在叶子 crate 里，shell 不再有第二份。

pub use flick_plugin_ui_gpui::footer::*;
