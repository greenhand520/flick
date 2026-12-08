//! 使用频率（frecency）存储的内存实现。
//!
//! Application 层持有该存储并在动作成功调用后记录使用；Runtime 通过
//! [`flick_domain::UsageStore`] 读取加成。第一版只保存在内存中，进程退出即丢失。

use flick_domain::{
    ActionId, UsageDisplay, UsageRecord, UsageStat, UsageStore, now_secs,
};
use std::collections::HashMap;
use std::sync::Mutex;

/// 一条内存记录：每个 `(action_id, item_id)` 各占一项。
#[derive(Clone, Default)]
struct Entry {
    display: UsageDisplay,
    stat: UsageStat,
}

/// 内存中的使用频率存储。
#[derive(Default)]
pub struct InMemoryUsageStore {
    /// (动作 id, item id) → 条目统计与展示信息。
    stats: Mutex<HashMap<(ActionId, String), Entry>>,
}

impl InMemoryUsageStore {
    /// 创建一个空存储。
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回某个动作当前的原始统计快照（测试与诊断用）；多 item 聚合。
    pub fn stat(&self, action_id: &ActionId) -> Option<UsageStat> {
        let stats = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut agg = UsageStat::default();
        let mut any = false;
        for ((id, _item), entry) in stats.iter() {
            if id != action_id {
                continue;
            }
            any = true;
            agg.count += entry.stat.count;
            agg.score += entry.stat.score;
            agg.last_used_secs = agg.last_used_secs.max(entry.stat.last_used_secs);
        }
        any.then_some(agg)
    }

    /// 以指定时间戳记录一次使用（普通动作，item 为空串）；`record_use` 与测试共用。
    pub fn record_use_at(&self, action_id: &ActionId, now_secs: u64) {
        self.record_display_at(action_id, UsageDisplay::action_only(), now_secs);
    }

    /// 以指定时间戳记录一次带展示信息的使用。
    pub fn record_display_at(&self, action_id: &ActionId, display: UsageDisplay, now_secs: u64) {
        if let Ok(mut stats) = self.stats.lock() {
            let entry = stats
                .entry((action_id.clone(), display.item_id.clone()))
                .or_default();
            entry.display = display;
            entry.stat.record(now_secs);
        }
    }
}

impl UsageStore for InMemoryUsageStore {
    fn frecency_boost(&self, action_id: &ActionId) -> f64 {
        let now = now_secs();
        self.stat(action_id)
            .map(|stat| stat.frecency_boost(now))
            .unwrap_or(0.0)
    }

    fn record_use(&self, action_id: &ActionId) {
        self.record_use_at(action_id, now_secs());
    }

    fn record_use_with_display(&self, action_id: &ActionId, display: UsageDisplay) {
        self.record_display_at(action_id, display, now_secs());
    }

    fn forget(&self, action_id: &ActionId, item_id: &str) {
        if let Ok(mut stats) = self.stats.lock() {
            stats.remove(&(action_id.clone(), item_id.to_string()));
        }
    }

    fn usage_handle(&self, action_id: &ActionId, item_id: &str) -> Option<String> {
        self.stats
            .lock()
            .ok()
            .and_then(|stats| stats.get(&(action_id.clone(), item_id.to_string())).cloned())
            .and_then(|entry| entry.display.handle)
    }

    fn recent(&self, limit: usize) -> Vec<UsageRecord> {
        let stats = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut records: Vec<UsageRecord> = stats
            .iter()
            .filter_map(|((action_id, item_id), entry)| {
                // 只统计真正用过的条目（`record` 一定会写 `last_used_secs`）。
                let last_used_secs = entry.stat.last_used_secs?;
                Some(UsageRecord {
                    action_id: action_id.clone(),
                    item_id: item_id.clone(),
                    handle: entry.display.handle.clone(),
                    title_override: entry.display.title.clone(),
                    icon_override: entry.display.icon.clone(),
                    plugin_id_override: entry.display.plugin_id.clone(),
                    plugin_name_override: entry.display.plugin_name.clone(),
                    last_used_secs,
                    count: entry.stat.count,
                })
            })
            .collect();
        // 时间降序；同一秒内再按次数降序、最后按 id+item 升序，
        // 保证排序结果与 `HashMap` 的迭代顺序无关（否则测试会偶发失败）。
        records.sort_by(|a, b| {
            b.last_used_secs
                .cmp(&a.last_used_secs)
                .then_with(|| b.count.cmp(&a.count))
                .then_with(|| a.action_id.as_str().cmp(b.action_id.as_str()))
                .then_with(|| a.item_id.cmp(&b.item_id))
        });
        records.truncate(limit);
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 记录一次使用后，同一动作立即获得非零加成。
    #[test]
    fn record_use_produces_boost() {
        let store = InMemoryUsageStore::new();
        let action = ActionId::from_static("flick.test.usage.v1.run");
        assert_eq!(store.frecency_boost(&action), 0.0);
        store.record_use(&action);
        assert!(store.frecency_boost(&action) >= 120.0);
        assert_eq!(store.stat(&action).map(|stat| stat.count), Some(1));
    }

    /// 不同动作互不影响。
    #[test]
    fn boosts_are_per_action() {
        let store = InMemoryUsageStore::new();
        let used = ActionId::from_static("flick.test.usage.v1.used");
        let other = ActionId::from_static("flick.test.usage.v1.other");
        store.record_use(&used);
        assert!(store.frecency_boost(&used) > 0.0);
        assert_eq!(store.frecency_boost(&other), 0.0);
    }

    /// 最近使用按时间降序，并遵守上限。
    ///
    /// 用 `record_use_at` 写入确定的时间戳：若两次 `record_use` 落在同一秒，
    /// 排序就失去依据（底层是 `HashMap`，迭代顺序不确定），测试会变成偶发失败。
    #[test]
    fn recent_returns_latest_first_and_respects_limit() {
        let store = InMemoryUsageStore::new();
        let a = ActionId::from_static("demo.a");
        let b = ActionId::from_static("demo.b");
        store.record_use_at(&a, 1_000);
        store.record_use_at(&b, 2_000);
        let recent = store.recent(1);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].action_id, b);
        assert_eq!(recent[0].count, 1);
        assert_eq!(recent[0].last_used_secs, 2_000);
    }

    /// 上限大于记录数时返回全部，仍按时间降序。
    #[test]
    fn recent_returns_all_records_in_descending_order() {
        let store = InMemoryUsageStore::new();
        let a = ActionId::from_static("demo.a");
        let b = ActionId::from_static("demo.b");
        store.record_use_at(&a, 1_000);
        store.record_use_at(&b, 2_000);
        let recent = store.recent(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].action_id, b);
        assert_eq!(recent[1].action_id, a);
    }

    /// 同一秒内的记录按次数降序、再按 id 升序，结果与 `HashMap` 迭代顺序无关。
    #[test]
    fn recent_breaks_same_second_ties_deterministically() {
        let store = InMemoryUsageStore::new();
        let a = ActionId::from_static("demo.a");
        let b = ActionId::from_static("demo.b");
        let c = ActionId::from_static("demo.c");
        store.record_use_at(&c, 1_000);
        store.record_use_at(&b, 1_000);
        store.record_use_at(&a, 1_000);
        store.record_use_at(&b, 1_000);
        let recent = store.recent(10);
        let ids: Vec<&str> = recent
            .iter()
            .map(|record| record.action_id.as_str())
            .collect();
        assert_eq!(ids, ["demo.b", "demo.a", "demo.c"]);
        assert_eq!(recent[0].count, 2);
        assert_eq!(recent[0].last_used_secs, 1_000);
    }

    /// 不同 item 各占一条；同 action 的 frecency 按 item 合并。
    #[test]
    fn items_recorded_separately_but_frecency_aggregates() {
        let store = InMemoryUsageStore::new();
        let action = ActionId::from_static("demo.search");
        store.record_use_with_display(
            &action,
            UsageDisplay {
                item_id: "engine:google".to_string(),
                title: Some("Google".to_string()),
                handle: Some("{\"engine\":\"google\"}".to_string()),
                ..Default::default()
            },
        );
        store.record_use_with_display(
            &action,
            UsageDisplay {
                item_id: "engine:bing".to_string(),
                title: Some("Bing".to_string()),
                ..Default::default()
            },
        );
        let recent = store.recent(10);
        assert_eq!(recent.len(), 2);
        assert!(recent.iter().any(|r| r.item_id == "engine:google"));
        // 两次使用同一 action（不同 item）→ 聚合 count=2。
        assert_eq!(store.stat(&action).map(|s| s.count), Some(2));
        store.forget(&action, "engine:google");
        let recent = store.recent(10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].item_id, "engine:bing");
    }
}
