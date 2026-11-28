//! 搜索结果合并（实现已迁到 `flick-search`）。
//!
//! 保留这个模块只为让 `crate::accumulate::…` 旧路径继续可用；
//! 新代码请直接 `use flick_search::{merge_execution_batch, MAX_RESULT_ROWS};`
//! 或经 `flick_application` 根级 re-export 使用。

pub use flick_search::merge::{MAX_RESULT_ROWS, merge_execution_batch};
