//! 动态搜索来源契约。
//!
//! [`SearchProvider`] 已迁入插件契约层 `flick_plugin::search`：它的签名
//! （`InputContext`、`SearchResult`）就是插件与宿主之间的搜索 I/O 词汇，
//! 与 `Plugin::search_providers` 同住一处才自洽。此处按原路径 re-export，
//! 宿主侧引用不改。

pub use flick_plugin::search::SearchProvider;
