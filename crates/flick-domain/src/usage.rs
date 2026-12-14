//! 使用频率（frecency）统计与学习接口。
//!
//! 设计文档《搜索匹配算法设计与约束》§4.6：frecency 由 Application 层注入，
//! 未启用时返回 `0`，不影响其它分数。这里只定义纯数据类型与纯公式，
//! 具体存储由上层实现。

use flick_plugin::id::ActionId;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// 单个动作的使用统计。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageStat {
    /// 累计使用次数。
    pub count: u64,
    /// 累计衰减分（每次使用前先按时间衰减再加 1）。
    pub score: f64,
    /// 最近一次使用时间（Unix 秒）。
    pub last_used_secs: Option<u64>,
}

impl UsageStat {
    /// 当前时间下的衰减分：`score * 0.5 ^ (age / 30 days)`。
    pub fn decayed_score(&self, now_secs: u64) -> f64 {
        let age_secs = now_secs.saturating_sub(self.last_used_secs.unwrap_or(now_secs)) as f64;
        self.score * 0.5f64.powf(age_secs / (30.0 * 86_400.0))
    }

    /// 记录一次使用：先衰减，再累加 1，并更新最近使用时间。
    pub fn record(&mut self, now_secs: u64) {
        let decayed = self.decayed_score(now_secs);
        self.score = decayed + 1.0;
        self.count += 1;
        self.last_used_secs = Some(now_secs);
    }

    /// 计算 frecency 加成：`min(180, round(recencyBonus + frequencyBonus))`。
    ///
    /// - `recencyBonus = 120 / (1 + hoursSinceLastUse / 4)`
    /// - `frequencyBonus = min(100, 25 * ln(1 + decayedScore))`
    pub fn frecency_boost(&self, now_secs: u64) -> f64 {
        let Some(last_used) = self.last_used_secs else {
            return 0.0;
        };
        let hours = now_secs.saturating_sub(last_used) as f64 / 3_600.0;
        let recency = 120.0 / (1.0 + hours / 4.0);
        let frequency = (25.0 * (1.0 + self.decayed_score(now_secs)).ln()).min(100.0);
        (recency + frequency).min(180.0).round()
    }
}

/// 「最近使用」的一条记录；与 [`UsageStat`] 不同，它只保留渲染需要的字段，
/// 且保证 `last_used_secs` 一定存在。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// 被使用的动作。
    pub action_id: ActionId,
    /// 该条记录在父动作内的稳定 item id；普通动作（无 item）为空串。
    pub item_id: String,
    /// Provider 自定义的不透明 JSON 句柄；宿主不解析，重执行时原样透传。
    pub handle: Option<String>,
    /// 结果自带标题（覆盖 catalog 回退）。
    pub title_override: Option<String>,
    /// 结果自带图标。
    pub icon_override: Option<String>,
    /// 结果所属插件 id（覆盖）。
    pub plugin_id_override: Option<String>,
    /// 结果所属插件名（覆盖）。
    pub plugin_name_override: Option<String>,
    /// 最近一次使用的 Unix 秒。
    pub last_used_secs: u64,
    /// 累计使用次数。
    pub count: u64,
}

/// 记录「一次使用」时可携带的条目/展示信息；普通动作全部留空。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageDisplay {
    /// 结果在父动作内的稳定 id；普通动作为空串。
    pub item_id: String,
    /// Provider 自定义的不透明 JSON 句柄；宿主不解析。
    pub handle: Option<String>,
    /// 结果自带标题（覆盖 catalog 回退）。
    pub title: Option<String>,
    /// 结果自带图标。
    pub icon: Option<String>,
    /// 结果所属插件 id（覆盖）。
    pub plugin_id: Option<String>,
    /// 结果所属插件名（覆盖）。
    pub plugin_name: Option<String>,
}

impl UsageDisplay {
    /// 普通动作（无 item/handle/override）。
    pub fn action_only() -> Self {
        Self::default()
    }
}

/// 当前 Unix 秒。
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// 使用频率存储接口；由 Application 层实现并注入 Runtime。
///
/// 未注入时 Runtime 视所有动作加成为 `0`。
pub trait UsageStore: Send + Sync {
    /// 返回某个动作当前的 frecency 加成（`0..=180`）。
    fn frecency_boost(&self, action_id: &ActionId) -> f64;
    /// 记录一次成功使用。
    fn record_use(&self, action_id: &ActionId);
    /// 记录一次成功使用，可携带条目/展示信息（默认忽略 display，退化为 `record_use`）。
    fn record_use_with_display(&self, action_id: &ActionId, _display: UsageDisplay) {
        self.record_use(action_id);
    }
    /// 删除一条最近使用记录（失效清理）；默认 no-op。
    fn forget(&self, _action_id: &ActionId, _item_id: &str) {}
    /// 取回一条最近使用记录携带的不透明句柄（重执行用）；默认 `None`。
    fn usage_handle(&self, _action_id: &ActionId, _item_id: &str) -> Option<String> {
        None
    }
    /// 返回最近使用过的动作，按时间降序。
    ///
    /// 默认实现返回空列表：未接入持久化统计时主页显示空态，
    /// 不需要每个实现都关心这个可选能力。
    fn recent(&self, _limit: usize) -> Vec<UsageRecord> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 刚使用一次的动作：recency 满额 120，frequency = 25·ln(2) ≈ 17。
    #[test]
    fn fresh_use_gets_recency_plus_frequency() {
        let mut stat = UsageStat::default();
        stat.record(1_000);
        assert_eq!(stat.frecency_boost(1_000), 137.0);
    }

    /// 时间越久加成越低。
    #[test]
    fn stale_use_decays() {
        let mut stat = UsageStat::default();
        stat.record(0);
        let fresh = stat.frecency_boost(0);
        let day = stat.frecency_boost(86_400);
        let month = stat.frecency_boost(30 * 86_400);
        assert!(fresh > day, "{fresh} > {day}");
        assert!(day > month, "{day} > {month}");
    }

    /// 频繁使用会叠加频率分，但总加成封顶 180。
    #[test]
    fn frequent_use_caps_at_180() {
        let mut stat = UsageStat::default();
        for _ in 0..50 {
            stat.record(1_000);
        }
        assert_eq!(stat.count, 50);
        assert!(stat.frecency_boost(1_000) <= 180.0);
        assert_eq!(stat.frecency_boost(1_000), 180.0);
    }

    /// 从未使用过的动作加成为 0。
    #[test]
    fn unused_action_has_no_boost() {
        assert_eq!(UsageStat::default().frecency_boost(1_000), 0.0);
    }

    /// 默认实现不返回任何记录（未启用持久化时主页显示空态）。
    #[test]
    fn default_recent_is_empty() {
        struct NullStore;
        impl UsageStore for NullStore {
            fn frecency_boost(&self, _: &ActionId) -> f64 {
                0.0
            }
            fn record_use(&self, _: &ActionId) {}
        }
        assert!(NullStore.recent(10).is_empty());
    }

    /// `UsageRecord` 携带 item 与展示覆盖字段，可往返序列化。
    #[test]
    fn usage_record_carries_item_and_overrides() {
        let record = UsageRecord {
            action_id: ActionId::from_static("demo.a"),
            item_id: "engine:google".to_string(),
            handle: Some("{\"engine\":\"google\",\"query\":\"rust\"}".to_string()),
            title_override: Some("Google".to_string()),
            icon_override: None,
            plugin_id_override: Some("flick.builtin.web_search".to_string()),
            plugin_name_override: Some("网页收藏".to_string()),
            last_used_secs: 1_000,
            count: 1,
        };
        let json = serde_json::to_string(&record).unwrap();
        let back: UsageRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back, record);
        assert_eq!(back.item_id, "engine:google");
    }

    /// `UsageDisplay::action_only` 是空 item、无 handle/override 的默认形态。
    #[test]
    fn usage_display_action_only_has_empty_item() {
        let display = UsageDisplay::action_only();
        assert_eq!(display.item_id, "");
        assert!(display.handle.is_none());
        assert!(display.title.is_none());
    }

    /// 默认 trait 实现：`record_use_with_display` 退化为 `record_use`，`forget` 为 no-op。
    #[test]
    fn default_display_and_forget_are_noops() {
        struct Counter(std::sync::Mutex<u32>);
        impl UsageStore for Counter {
            fn frecency_boost(&self, _: &ActionId) -> f64 {
                0.0
            }
            fn record_use(&self, _: &ActionId) {
                *self.0.lock().unwrap() += 1;
            }
        }
        let store = Counter(std::sync::Mutex::new(0));
        store.record_use_with_display(
            &ActionId::from_static("demo.a"),
            UsageDisplay {
                item_id: "x".to_string(),
                ..Default::default()
            },
        );
        assert_eq!(*store.0.lock().unwrap(), 1);
        store.forget(&ActionId::from_static("demo.a"), "x");
    }
}
