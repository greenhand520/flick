//! 搜索面板状态机（presenter）。
//!
//! 本模块持有逻辑面板状态，与原生 UI 窗口无关，也不依赖任何 GUI 框架
//! （只用 `flick-domain` 的协议类型）。各 UI 外壳（gpui / iced 等）应直接复用
//! 这里的 `PanelState`/`PanelEvent`/`PanelAction`，从而做到「面板交互逻辑只有一份、
//! 且能在无 GUI 下单元测试」。
//!
//! 关闭原生窗口会隐藏面板，但会在一段短暂且有界的恢复期内
//! 保留其逻辑会话。

mod events;
mod selection;
mod state;
#[cfg(test)]
mod tests;

pub use events::{PanelAction, PanelEvent};
pub use selection::SelectionState;
pub use state::{PanelState, SearchModeState};

/// 结果区默认展示条数上限（与核心设置 `search.result_limit` 的声明默认值一致）。
///
/// 外壳启动时会用 [`PanelState::set_result_limit`] 覆盖为设置系统中的实际值。
pub const DEFAULT_RESULT_LIMIT: usize = 16;
