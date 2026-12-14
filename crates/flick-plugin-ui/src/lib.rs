//! 插件界面的**与渲染无关的那一半**：Surface 的注册信息与创建输入
//! （[`registry::NativeSurfaceInit`]）、度量与窗口尺寸口径、主题取值、窗口控制
//! 风格推断、字体与图标探测、屏幕几何，以及插件与宿主之间关于窗口的那套词汇
//! （[`window::WindowCommand`] / [`window::SurfaceQueue`] / [`window::SurfaceExecutor`]）。
//! **不依赖任何 gpui crate**。
//!
//! 另一半是 `flick-plugin-ui-gpui`：它只负责把这些抽象画到屏幕上，`&mut App`
//! 只在那一半里出现。daemon 只需要知道「有哪些 Surface、该开多大窗」，所以它的
//! 依赖图里只需要本 crate。

pub mod fonts;
pub mod geometry;
pub mod icon;
pub mod metrics;
pub mod placement;
pub mod registry;
pub mod screen;
pub mod search;
pub mod theme;
pub mod window;
pub mod window_controls;

pub use fonts::{ui_font_family, ui_mono_font_family};
pub use icon::{is_svg_bytes, plugin_icon_bytes};
pub use geometry::{DETACHED_MIN_SIDE, DETACHED_PAD_V, DETACHED_WIDTH, PANEL_INPUT_HEIGHT};
pub use metrics::{BUTTON_RADIUS, CARD_RADIUS, Metrics, PANEL_WIDTH};
pub use placement::{
    DETACHED_CASCADE_STEP, DETACHED_CASCADE_WRAP, DETACHED_TITLEBAR_HEIGHT, cascade_offset,
    detached_bounds, detached_chrome_height, detached_max_side, detached_size,
    embedded_content_budget, footer_reserve_height, title_bar_height,
};
pub use registry::{
    NativeSurfaceInit, NativeSurfaceMetaEntry, NativeSurfaceRegistry, SurfaceViewFactory,
    downcast_factory,
};
pub use screen::{install_screen, screen};
pub use search::SurfaceSearchEvent;
pub use theme::{ThemeMode, UiTheme, resolve};
pub use window::{
    CommandQueue, FooterSlotKind, SlotPicker, SurfaceExecutor, SurfaceQueue, WindowCommand,
    drain_footer_writes,
};
pub use window_controls::{
    WindowControlIconSet, WindowControlKind, detect_auto_style, detect_auto_style_from_env,
    icon_set,
};
