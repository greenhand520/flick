//! 使用统计的 SQLite 持久化实现。
//!
//! 设计文档《搜索匹配算法设计与约束》§4.6 / 本仓库设置扩展设计 §6：
//! frecency 加成与「最近使用」列表都由这里持久化，进程重启后不丢。

use std::sync::Arc;

use flick_domain::{ActionId, UsageDisplay, UsageRecord, UsageStat, UsageStore};

use crate::error::DataError;
use crate::store::StorageManager;

/// 基于 [`StorageManager`] 的使用统计存储。
///
/// 不实现 `Debug`：[`StorageManager`] 内部持有数据库连接与主密钥来源，
/// 手写 `Debug` 只会带来泄漏风险而没有调试价值。
#[derive(Clone)]
pub struct SqliteUsageStore {
    /// 底层权威数据库。
    storage: Arc<StorageManager>,
}

impl SqliteUsageStore {
    /// 用给定的存储管理器构造。
    pub fn new(storage: Arc<StorageManager>) -> Self {
        Self { storage }
    }

    /// 读取某个动作的统计（无记录时返回 `None`）。
    pub fn stat(&self, action_id: &ActionId) -> Result<Option<UsageStat>, DataError> {
        self.storage.usage_stat(action_id)
    }

    /// 在指定时间点记录一次成功使用。
    pub fn record_use_at(&self, action_id: &ActionId, now_secs: u64) -> Result<(), DataError> {
        self.storage.record_usage_at(action_id, now_secs)
    }

    /// 读取某条记录的 provider 句柄（无记录或空句柄返回 `None`）。
    pub fn handle(&self, action_id: &ActionId, item_id: &str) -> Option<String> {
        self.storage.usage_handle(action_id, item_id).ok().flatten()
    }
}

impl UsageStore for SqliteUsageStore {
    fn frecency_boost(&self, action_id: &ActionId) -> f64 {
        // 读失败视为「没有统计」，不让一次数据库抖动影响搜索。
        match self.storage.usage_stat(action_id) {
            Ok(Some(stat)) => stat.frecency_boost(flick_domain::now_secs()),
            Ok(None) => 0.0,
            Err(error) => {
                tracing::warn!(%error, "failed to read usage stat");
                0.0
            }
        }
    }

    fn record_use(&self, action_id: &ActionId) {
        // 写失败只告警：统计是锦上添花，不能影响动作本身的结果。
        if let Err(error) = self
            .storage
            .record_usage_at(action_id, flick_domain::now_secs())
        {
            tracing::warn!(%error, "failed to persist usage stat");
        }
    }

    fn record_use_with_display(&self, action_id: &ActionId, display: UsageDisplay) {
        if let Err(error) =
            self.storage
                .record_usage_with_display(action_id, &display, flick_domain::now_secs())
        {
            tracing::warn!(%error, "failed to persist usage stat");
        }
    }

    fn forget(&self, action_id: &ActionId, item_id: &str) {
        if let Err(error) = self.storage.forget_usage(action_id, item_id) {
            tracing::warn!(%error, "failed to forget usage record");
        }
    }

    fn usage_handle(&self, action_id: &ActionId, item_id: &str) -> Option<String> {
        self.handle(action_id, item_id)
    }

    fn recent(&self, limit: usize) -> Vec<UsageRecord> {
        match self.storage.recent_usage(limit) {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(%error, "failed to read recent usage");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::crypto::{FixedMasterKeySource, MasterKey};
    use crate::paths::DataDirectories;

    fn store(temp: &tempfile::TempDir) -> SqliteUsageStore {
        let root = temp.path();
        let dirs = DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let keys = Arc::new(FixedMasterKeySource(MasterKey {
            key_id: "test-1".to_string(),
            bytes: [7u8; 32],
        }));
        SqliteUsageStore::new(Arc::new(
            StorageManager::open(dirs, keys).expect("storage manager"),
        ))
    }

    #[test]
    fn usage_store_records_and_reads_back() {
        let temp = tempfile::tempdir().unwrap();
        let store = store(&temp);
        let action = ActionId::from_static("demo.a");
        store.record_use_at(&action, 1_000).expect("record");
        let stat = store.stat(&action).expect("stat").expect("some");
        assert_eq!(stat.count, 1);
        assert_eq!(stat.last_used_secs, Some(1_000));
        assert!((stat.score - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn usage_store_recent_matches_in_memory_order() {
        let temp = tempfile::tempdir().unwrap();
        let store = store(&temp);
        let a = ActionId::from_static("demo.a");
        let b = ActionId::from_static("demo.b");
        let c = ActionId::from_static("demo.c");
        store.record_use_at(&c, 1_000).expect("record c");
        store.record_use_at(&b, 1_000).expect("record b");
        store.record_use_at(&a, 2_000).expect("record a");
        let recent: Vec<String> = store
            .recent(10)
            .into_iter()
            .map(|record| record.action_id.to_string())
            .collect();
        // 时间降序，同秒按 count 降序，再按 id 升序（与 InMemoryUsageStore 一致）。
        assert_eq!(recent, vec!["demo.a", "demo.b", "demo.c"]);
    }

    #[test]
    fn sqlite_store_records_display_and_forgets() {
        let temp = tempfile::tempdir().unwrap();
        let store = store(&temp);
        let action = ActionId::from_static("demo.search");
        let display = flick_domain::UsageDisplay {
            item_id: "engine:google".to_string(),
            handle: Some("{\"engine\":\"google\"}".to_string()),
            title: Some("Google".to_string()),
            plugin_id: Some("demo.plugin".to_string()),
            ..Default::default()
        };
        store.record_use_with_display(&action, display);
        let recent = store.recent(10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].item_id, "engine:google");
        assert_eq!(recent[0].title_override.as_deref(), Some("Google"));
        assert_eq!(
            store.handle(&action, "engine:google"),
            Some("{\"engine\":\"google\"}".to_string())
        );
        store.forget(&action, "engine:google");
        assert!(store.recent(10).is_empty());
    }
}
