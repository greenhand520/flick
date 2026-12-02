//! 插件命名空间数据存储契约。

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// 插件数据访问错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PluginDataError {
    /// 宿主没有注入存储。
    #[error("plugin data store unavailable")]
    Unavailable,
    /// key 非法（空、过长或含 NUL）。
    #[error("invalid plugin data key: {0}")]
    InvalidKey(String),
    /// 底层存储错误。
    #[error("plugin data backend error: {0}")]
    Backend(String),
    /// JSON 编解码错误。
    #[error("plugin data decode error: {0}")]
    Decode(String),
}

/// 插件命名空间键值存储；宿主负责注入，插件只拿到 trait 对象。
pub trait PluginDataStore: Send + Sync {
    /// 读取一个键的 JSON 值；不存在返回 `None`。
    fn get(&self, plugin_id: &str, key: &str) -> Result<Option<Value>, PluginDataError>;
    /// 写入或覆盖一个键。
    fn set(&self, plugin_id: &str, key: &str, value: &Value) -> Result<(), PluginDataError>;
    /// 删除一个键，返回是否确实删除。
    fn delete(&self, plugin_id: &str, key: &str) -> Result<bool, PluginDataError>;
    /// 按前缀列出键值。
    fn list(&self, plugin_id: &str, prefix: &str) -> Result<Vec<(String, Value)>, PluginDataError>;
    /// 清空某个插件的全部数据，返回删除条数。
    fn clear(&self, plugin_id: &str) -> Result<usize, PluginDataError>;
}

/// 校验插件数据 key；空、超过 256 字节或含 NUL 均拒绝。
pub(crate) fn validate_key(key: &str) -> Result<(), PluginDataError> {
    if key.is_empty() || key.len() > 256 || key.contains('\0') {
        return Err(PluginDataError::InvalidKey(key.to_string()));
    }
    Ok(())
}

/// 供 `PluginContext::data_get` 复用的反序列化辅助。
pub(crate) fn decode_value<T: DeserializeOwned>(value: Value) -> Result<T, PluginDataError> {
    serde_json::from_value(value).map_err(|error| PluginDataError::Decode(error.to_string()))
}

/// 供 `PluginContext::data_set` 复用的序列化辅助。
pub(crate) fn encode_value<T: Serialize>(value: &T) -> Result<Value, PluginDataError> {
    serde_json::to_value(value).map_err(|error| PluginDataError::Decode(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConfigSnapshot, HostInfo, NoopPaths, PluginContext};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// 内存版插件数据存储，用于验证命名空间隔离。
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

        fn list(&self, plugin_id: &str, prefix: &str) -> Result<Vec<(String, Value)>, PluginDataError> {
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

    fn test_context(plugin_id: &str) -> PluginContext {
        PluginContext::new(
            tokio_util::sync::CancellationToken::new(),
            Arc::new(HostInfo::default()),
            ConfigSnapshot::empty(),
            plugin_id,
            Arc::new(NoopPaths),
        )
    }

    #[test]
    fn plugin_context_data_round_trip_and_namespace_isolation() {
        let store = Arc::new(FakeStore::default());
        let ctx_a = test_context("a").with_data(store.clone());
        let ctx_b = test_context("b").with_data(store);
        ctx_a.data_set("k", &42u32).expect("set");
        assert_eq!(ctx_a.data_get::<u32>("k").expect("get"), Some(42));
        assert_eq!(ctx_b.data_get::<u32>("k").expect("get"), None);
        assert_eq!(ctx_a.data_list("").expect("list").len(), 1);
        assert!(ctx_a.data_delete("k").expect("delete"));
        assert_eq!(ctx_a.data_clear().expect("clear"), 0);
    }

    #[test]
    fn data_methods_require_injected_store_and_valid_keys() {
        let ctx = test_context("demo");
        assert_eq!(ctx.data_get::<u32>("k"), Err(PluginDataError::Unavailable));
        let store = Arc::new(FakeStore::default());
        let ctx = ctx.with_data(store);
        assert!(matches!(ctx.data_get::<u32>(""), Err(PluginDataError::InvalidKey(_))));
        assert!(ctx.data_set("k", &1u32).is_ok());
    }
}
