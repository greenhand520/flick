//! 显示器几何的跨平台契约。

/// 一块显示器在逻辑坐标系中的矩形（单位：逻辑像素）。
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorRect {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 显示器几何能力。
pub trait ScreenGeometry: Send + Sync {
    fn monitors(&self) -> Vec<MonitorRect>;
    fn primary_monitor(&self) -> Option<MonitorRect>;
    fn pointer_monitor(&self) -> Option<MonitorRect>;
    fn monitor_at(&self, x: f64, y: f64) -> Option<MonitorRect>;
    fn monitor_with_origin(&self, x: f64, y: f64) -> Option<MonitorRect>;
    fn cursor_position(&self) -> Option<(f64, f64)>;
}

/// 未注入实现时的 no-op 实现：独立测试仍可启动。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopScreenGeometry;

impl ScreenGeometry for NoopScreenGeometry {
    fn monitors(&self) -> Vec<MonitorRect> {
        Vec::new()
    }
    fn primary_monitor(&self) -> Option<MonitorRect> {
        None
    }
    fn pointer_monitor(&self) -> Option<MonitorRect> {
        None
    }
    fn monitor_at(&self, _x: f64, _y: f64) -> Option<MonitorRect> {
        None
    }
    fn monitor_with_origin(&self, _x: f64, _y: f64) -> Option<MonitorRect> {
        None
    }
    fn cursor_position(&self) -> Option<(f64, f64)> {
        None
    }
}
