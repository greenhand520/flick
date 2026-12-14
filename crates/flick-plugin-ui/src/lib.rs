//! 插件界面的**与渲染无关的那一半**：Surface 的注册信息、度量与窗口尺寸口径、
//! 主题取值、窗口控制风格推断，以及插件向宿主提出的窗口请求
//! （[`window::WindowCommand`]）。**不依赖任何 gpui crate**。
//!
//! 另一半是 `flick-plugin-ui-gpui`：它只负责把这些抽象画到屏幕上。daemon 只需要
//! 知道「有哪些 Surface、该开多大窗」，所以它的依赖图里只需要本 crate。

pub mod geometry;
pub mod metrics;
pub mod placement;
pub mod registry;

pub use geometry::{DETACHED_MIN_SIDE, DETACHED_PAD_V, DETACHED_WIDTH, PANEL_INPUT_HEIGHT};
pub use metrics::{BUTTON_RADIUS, CARD_RADIUS, Metrics, PANEL_WIDTH};
pub use placement::{
    DETACHED_CASCADE_STEP, DETACHED_CASCADE_WRAP, DETACHED_TITLEBAR_HEIGHT, cascade_offset,
    detached_bounds, detached_chrome_height, detached_max_side, detached_size,
    embedded_content_budget, footer_reserve_height, title_bar_height,
};
pub use registry::{
    NativeSurfaceMetaEntry, NativeSurfaceRegistry, SurfaceViewFactory, downcast_factory,
};
