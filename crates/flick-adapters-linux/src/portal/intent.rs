//! UI 意图转发边界：宿主把 Portal 快捷键映射成 [`UiIntent`]。

use crate::session::toggle_search_shortcut_id;
use flick_domain::UiIntent;

/// 用于转发 UI 意图（显示/隐藏搜索面板）的 trait。
pub trait IntentSink: Send + Sync {
    fn send_intent(&self, intent: UiIntent);

    /// 快捷键被激活。
    ///
    /// 默认行为保持 Phase 0 语义：只有 `show-search` 会切换搜索面板，
    /// 其它 id 一律忽略。宿主可覆盖此方法以分派用户自定义绑定。
    fn activate_shortcut(&self, shortcut_id: &str) {
        if shortcut_id == toggle_search_shortcut_id() {
            // 快捷键是切换语义：可见则收起、不可见则唤起。
            self.send_intent(UiIntent::ToggleSearchPanel);
        }
    }
}
