//! 基于 SQLite 的插件命名空间数据存储。

use std::sync::Arc;

use flick_domain::plugin_data::{PluginDataError, PluginDataStore};
use serde_json::Value;

use crate::store::StorageManager;

/// SQLite 插件数据存储。
#[derive(Clone)]
pub struct SqlitePluginDataStore {
    manager: Arc<StorageManager>,
}

impl SqlitePluginDataStore {
    /// 绑定一个共享的存储管理器。
    pub fn new(manager: Arc<StorageManager>) -> Self {
        Self { manager }
    }
}

impl PluginDataStore for SqlitePluginDataStore {
    fn get(&self, plugin_id: &str, key: &str) -> Result<Option<Value>, PluginDataError> {
        self.manager
            .plugin_data_get(plugin_id, key)
            .map_err(|error| PluginDataError::Backend(error.to_string()))?
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|error| PluginDataError::Decode(error.to_string()))
            })
            .transpose()
    }

    fn set(&self, plugin_id: &str, key: &str, value: &Value) -> Result<(), PluginDataError> {
        let raw =
            serde_json::to_string(value).map_err(|error| PluginDataError::Decode(error.to_string()))?;
        self.manager
            .plugin_data_set(plugin_id, key, &raw)
            .map_err(|error| PluginDataError::Backend(error.to_string()))
    }

    fn delete(&self, plugin_id: &str, key: &str) -> Result<bool, PluginDataError> {
        self.manager
            .plugin_data_delete(plugin_id, key)
            .map(|count| count > 0)
            .map_err(|error| PluginDataError::Backend(error.to_string()))
    }

    fn list(&self, plugin_id: &str, prefix: &str) -> Result<Vec<(String, Value)>, PluginDataError> {
        let rows = self
            .manager
            .plugin_data_list(plugin_id, prefix)
            .map_err(|error| PluginDataError::Backend(error.to_string()))?;
        rows.into_iter()
            .map(|(key, raw)| {
                serde_json::from_str(&raw)
                    .map(|value| (key, value))
                    .map_err(|error| PluginDataError::Decode(error.to_string()))
            })
            .collect()
    }

    fn clear(&self, plugin_id: &str) -> Result<usize, PluginDataError> {
        self.manager
            .plugin_data_clear(plugin_id)
            .map_err(|error| PluginDataError::Backend(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DataDirectories, FixedMasterKeySource, MasterKey, StorageManager};

    #[test]
    fn sqlite_store_round_trips_json() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let dirs = DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root.join("runtime"),
        );
        let manager = Arc::new(
            StorageManager::open(
                dirs,
                Arc::new(FixedMasterKeySource(MasterKey {
                    key_id: "test-plugin-data".into(),
                    bytes: [9u8; 32],
                })),
            )
            .expect("open"),
        );
        let store = SqlitePluginDataStore::new(manager);
        let value = serde_json::json!({"hello": "world"});
        store.set("demo", "k", &value).expect("set");
        assert_eq!(store.get("demo", "k").expect("get"), Some(value));
    }
}
