//! 显示器几何的跨平台契约。
//!
//! 契约本身住在 `flick-plugin`（插件用同一份尺寸口径算窗口位置，不该为此依赖
//! 整个平台层），这里只把类型转出，宿主侧的 `impl ScreenGeometry` 照旧写在本 crate。

pub use flick_plugin::{MonitorRect, NoopScreenGeometry, ScreenGeometry};
