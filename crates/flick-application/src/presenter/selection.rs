//! 结果列表选中态。

use flick_domain::SearchResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionState {
    pub index: usize,
    pub total: usize,
    /// 用户是否手动上下移动过；未移动时回车默认取关键词组第一条。
    pub user_moved: bool,
}

impl SelectionState {
    pub fn new() -> Self {
        Self {
            index: 0,
            total: 0,
            user_moved: false,
        }
    }

    pub fn set_total(&mut self, total: usize) {
        self.total = total;
        if total == 0 {
            self.index = 0;
        } else if self.index >= total {
            self.index = total - 1;
        }
    }

    /// 新一批结果到达时重置选中：清 `user_moved`，把 index 落到「第一段第一条」。
    ///
    /// routes 已按 展示段稳定排序，首段的条目位于列表最前，
    /// 因此只需落到 index 0（空列表时同样为 0）。
    pub fn reset_for(&mut self, routes: &[SearchResult]) {
        self.total = routes.len();
        self.user_moved = false;
        self.index = 0;
    }

    pub fn move_up(&mut self) {
        if self.total > 0 && self.index > 0 {
            self.index -= 1;
            self.user_moved = true;
        }
    }

    pub fn move_down(&mut self) {
        if self.total > 0 && self.index + 1 < self.total {
            self.index += 1;
            self.user_moved = true;
        }
    }

    pub fn selected<'a>(&self, routes: &'a [SearchResult]) -> Option<&'a SearchResult> {
        (self.total > 0).then(|| routes.get(self.index)).flatten()
    }
}

impl Default for SelectionState {
    fn default() -> Self {
        Self::new()
    }
}
