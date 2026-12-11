//! Surface 的注册信息与窗口尺寸口径（纯逻辑，**不依赖 gpui**）。
//!
//! daemon 只需要知道「有哪些 Surface、该开多大窗」；渲染在 `flick-surface-gpui`。
//! 两者拆开是为了让 daemon 的依赖图里不出现 gpui。

pub mod geometry;
pub mod metrics;
pub mod registry;

pub use geometry::{
    DETACHED_MIN_SIDE, DETACHED_PAD_V, DETACHED_TITLEBAR_HEIGHT, DETACHED_WIDTH,
    detached_bounds, detached_chrome_height, detached_size, embedded_content_budget,
    footer_reserve_height, title_bar_height,
};
pub use metrics::{BUTTON_RADIUS, CARD_RADIUS, Metrics, PANEL_WIDTH};
pub use registry::{
    NativeSurfaceMetaEntry, NativeSurfaceRegistry, SurfaceViewFactory,
};
