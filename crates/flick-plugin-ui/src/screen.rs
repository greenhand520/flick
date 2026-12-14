//! 当前进程注入的显示器几何能力。
//!
//! 「屏幕多大、光标在哪块屏」是尺寸口径的输入（`placement::detached_bounds`），
//! 与是不是 gpui 无关：宿主在启动时把平台实现塞进来一次，之后内嵌面板、独立
//! 窗口、宿主为插件进程开的窗都问同一份。
//!
//! 探屏失败时退回 no-op：拿不到屏幕就按默认尺寸放窗口，而不是不开窗。

use std::sync::Arc;
use std::sync::OnceLock;

static SCREEN: OnceLock<Arc<dyn flick_platform::ScreenGeometry>> = OnceLock::new();

/// 当前进程注入的显示器几何能力。
///
/// 由外壳在启动时通过 [`install_screen`] 注入；未注入时退回 no-op。
pub fn screen() -> Arc<dyn flick_platform::ScreenGeometry> {
    SCREEN
        .get()
        .cloned()
        .unwrap_or_else(|| Arc::new(flick_platform::NoopScreenGeometry))
}

/// 安装显示器几何能力（宿主启动时调一次，重复调用以第一次为准）。
pub fn install_screen(screen: Arc<dyn flick_platform::ScreenGeometry>) {
    let _ = SCREEN.set(screen);
}

#[cfg(test)]
mod tests {
    use super::screen;

    /// 没注入时也必须给出可用实现，否则开窗路径会 panic 在解引用上。
    #[test]
    fn screen_falls_back_to_noop() {
        let screen = screen();
        // no-op 实现不 panic、能回答 monitor 查询（返回 None 即可）。
        let _ = screen.primary_monitor();
        let _ = screen.pointer_monitor();
    }
}
