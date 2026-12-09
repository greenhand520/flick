//! `flick-search` — 搜索匹配的纯函数层。
//!
//! 这里只负责「文本 → 匹配档位/字段/质量分」「输入上下文 → 可消费 facet」
//! 以及「搜索结果合并」的纯计算，不持有注册表、不做 I/O、不依赖 tokio。
//! 调度与候选遍历仍由 `flick-runtime` 的注册表负责。

pub mod merge;
pub mod plugin_index;
pub mod provider;
pub mod rank;
pub mod result;
pub mod score;
pub mod searcher;

pub use merge::{MAX_RESULT_ROWS, merge_execution_batch};
pub use plugin_index::PluginIndex;
pub use provider::{ProviderHandle, ProviderRegistry, SearchProvider};
pub use searcher::Searcher;
pub use rank::{rank_candidates, RankCandidate, RankedAction};
pub use result::{merge_execution_results, project_action_match, project_route_item};
pub use score::{
    ActionMatch, EntryKind, MatchScope, MatchTier, MatchedEntry, match_input,
    match_input_with_plugin, score_action,
};
