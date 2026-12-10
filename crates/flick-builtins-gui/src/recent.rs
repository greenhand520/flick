//! 符号插件「最近使用」列表的 MRU 操作与持久化辅助。

use std::sync::Arc;

use flick_domain::plugin_data::PluginDataStore;
use serde_json::{Value, json};

/// 把一个条目推入最近使用列表：最新在前，去重，超出容量截断。
pub fn push_recent(items: &mut Vec<String>, value: impl Into<String>, limit: usize) {
    if limit == 0 {
        items.clear();
        return;
    }
    let value = value.into();
    items.retain(|item| item != &value);
    items.insert(0, value);
    items.truncate(limit);
}

/// 从插件数据存储读取最近使用列表；不存在、类型不符或出错时返回空列表。
pub fn load_recent(
    store: Option<&Arc<dyn PluginDataStore>>,
    plugin_id: &str,
    key: &str,
) -> Vec<String> {
    let Some(store) = store else {
        return Vec::new();
    };
    let Ok(Some(value)) = store.get(plugin_id, key) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// 保存最近使用列表到插件数据存储；写入失败时静默降级。
pub fn save_recent(
    store: Option<&Arc<dyn PluginDataStore>>,
    plugin_id: &str,
    key: &str,
    items: &[String],
) {
    let Some(store) = store else {
        return;
    };
    let _ = store.set(plugin_id, key, &json!(items));
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::plugin_data::{PluginDataError, PluginDataStore};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// 测试用内存数据存储。
    #[derive(Default)]
    struct FakeStore {
        values: Mutex<HashMap<(String, String), Value>>,
    }

    impl PluginDataStore for FakeStore {
        fn get(&self, plugin_id: &str, key: &str) -> Result<Option<Value>, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .get(&(plugin_id.to_string(), key.to_string()))
                .cloned())
        }

        fn set(&self, plugin_id: &str, key: &str, value: &Value) -> Result<(), PluginDataError> {
            self.values
                .lock()
                .unwrap()
                .insert((plugin_id.to_string(), key.to_string()), value.clone());
            Ok(())
        }

        fn delete(&self, plugin_id: &str, key: &str) -> Result<bool, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .remove(&(plugin_id.to_string(), key.to_string()))
                .is_some())
        }

        fn list(
            &self,
            plugin_id: &str,
            prefix: &str,
        ) -> Result<Vec<(String, Value)>, PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .iter()
                .filter(|((id, key), _)| id == plugin_id && key.starts_with(prefix))
                .map(|((_, key), value)| (key.clone(), value.clone()))
                .collect())
        }

        fn clear(&self, plugin_id: &str) -> Result<usize, PluginDataError> {
            let mut values = self.values.lock().unwrap();
            let before = values.len();
            values.retain(|(id, _), _| id != plugin_id);
            Ok(before - values.len())
        }
    }

    #[test]
    fn push_recent_dedupes_and_moves_to_front() {
        let mut items = vec!["a".into(), "b".into(), "c".into()];
        push_recent(&mut items, "b", 3);
        assert_eq!(items, vec!["b", "a", "c"]);
        push_recent(&mut items, "d", 3);
        assert_eq!(items, vec!["d", "b", "a"]);
    }

    #[test]
    fn push_recent_respects_limit() {
        let mut items = Vec::new();
        for value in ["a", "b", "c"] {
            push_recent(&mut items, value, 2);
        }
        assert_eq!(items, vec!["c", "b"]);
    }

    #[test]
    fn load_recent_handles_missing_and_invalid_payloads() {
        let store: Arc<dyn PluginDataStore> = Arc::new(FakeStore::default());
        let store_ref: Option<&Arc<dyn PluginDataStore>> = Some(&store);
        assert!(load_recent(store_ref, "demo", "recent.emoji").is_empty());
        assert!(load_recent(None, "demo", "recent.emoji").is_empty());

        store
            .set("demo", "recent.emoji", &json!(["😀", "❤️"]))
            .unwrap();
        assert_eq!(
            load_recent(store_ref, "demo", "recent.emoji"),
            vec!["😀", "❤️"]
        );

        store
            .set("demo", "recent.emoji", &json!("not-an-array"))
            .unwrap();
        assert!(load_recent(store_ref, "demo", "recent.emoji").is_empty());
    }

    #[test]
    fn save_recent_round_trips_through_store() {
        let store: Arc<dyn PluginDataStore> = Arc::new(FakeStore::default());
        let store_ref: Option<&Arc<dyn PluginDataStore>> = Some(&store);
        let items = vec!["😀".to_string(), "❤️".to_string()];
        save_recent(store_ref, "demo", "recent.emoji", &items);
        assert_eq!(load_recent(store_ref, "demo", "recent.emoji"), items);
    }
}
