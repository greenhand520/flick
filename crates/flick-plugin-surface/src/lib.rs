//! Surface 的注册信息与窗口尺寸口径（纯逻辑，**不依赖 gpui**）。
//!
//! daemon 只需要知道「有哪些 Surface、该开多大窗」；渲染在 `flick-plugin-ui-gpui`。
//! 两者拆开是为了让 daemon 的依赖图里不出现 gpui。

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
