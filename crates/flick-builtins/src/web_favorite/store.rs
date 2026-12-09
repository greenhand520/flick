//! 插件自管数据存储：一份 JSON 文档存在宿主提供的插件数据库里，内存缓存供高频读取。
//!
//! 需求（6）：数据管理由插件自己实现——插件不再向 flick 注册 settings 声明，
//! 但持久化交给宿主注入的 [`PluginDataStore`]（`flick-data` 的 SQLite 实现，
//! daemon 启动时注入），插件只认这个 trait：整个
//! [`AppData`] 序列化成一份 JSON 文档，key 为 [`DATA_KEY`]。
//!
//! 图标例外：自定义图标的**字节**不能塞进 JSON（渲染位图要真实文件路径），
//! 所以图标文件仍落在插件数据目录 `<data_dir>/icons/`，由
//! [`super::icon_store`] 管理；JSON 里只存文件名。
//!
//! 结构：[`Store`] = 内存态 `RwLock<AppData>` + 可选的宿主存储句柄。激活时
//! [`Store::init`] 从存储装载（缺记录时播种内置数据），此后动作与 Provider
//! 走 [`Store::with`] 读内存，管理界面走 [`Store::update`] 写内存并回写存储。
//! 没有注入存储（单测/无宿主）时退化为纯内存，功能不受影响。

use std::sync::{Arc, RwLock};

use flick_domain::PluginContext;
use flick_domain::plugin_data::PluginDataStore;
use serde_json::Value;

use super::model::AppData;

/// 整份自管数据在插件命名空间里的键名。
pub const DATA_KEY: &str = "data";

/// 宿主侧持久层句柄：插件命名空间 + 存储本身。
///
/// `PluginContext` 不能 Clone，激活结束后就没了，所以激活期把
/// [`PluginContext::data_store`] 返回的 `Arc` 和 `plugin_id` 一起存下来，
/// 让后续每次保存都能直接写库。
#[derive(Clone)]
struct Persistent {
    /// 宿主注入的插件数据存储。
    store: Arc<dyn PluginDataStore>,
    /// 本插件的命名空间。
    plugin_id: String,
}

impl Persistent {
    /// 读一份 JSON 文档；不存在返回 `None`。
    fn load(&self) -> Option<Value> {
        match self.store.get(&self.plugin_id, DATA_KEY) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(%error, "web_favorite 读取自管数据失败");
                None
            }
        }
    }

    /// 写一份 JSON 文档；失败只记日志（内存态已更新，下次保存会重试）。
    fn save(&self, data: &AppData) {
        let value = match serde_json::to_value(data) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(%error, "web_favorite 序列化自管数据失败");
                return;
            }
        };
        if let Err(error) = self.store.set(&self.plugin_id, DATA_KEY, &value) {
            tracing::warn!(%error, "web_favorite 写入自管数据失败");
        }
    }
}

/// 插件自管数据存储。
pub struct Store {
    /// 内存态数据；所有读取方共享。
    data: RwLock<AppData>,
    /// 宿主持久层；`None` 时只保留内存态。
    persistent: Option<Persistent>,
}

impl Store {
    /// 空存储：默认内置数据、无持久层（单测用）。
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self {
            data: RwLock::new(AppData::default()),
            persistent: None,
        })
    }

    /// 激活期初始化：从宿主存储装载，缺记录时播种默认值。
    ///
    /// 存储不可用或数据解析失败都视为「无有效记录」，回退默认数据——插件
    /// 坏了配置不应拖垮整个 Flick；后续任何一次保存都会把坏记录覆盖掉。
    pub fn init(ctx: &PluginContext) -> Arc<Self> {
        let persistent = ctx.data_store().ok().map(|store| Persistent {
            store: Arc::clone(store),
            plugin_id: ctx.plugin_id.clone(),
        });
        let mut data = AppData::default();
        if let Some(persistent) = persistent.as_ref() {
            if let Some(value) = persistent.load() {
                match serde_json::from_value::<AppData>(value) {
                    Ok(saved) => data = Self::reconcile(saved),
                    Err(error) => {
                        tracing::warn!(%error, "web_favorite 解析自管数据失败，使用默认数据");
                    }
                }
            }
            // 首次播种：把默认数据写进存储，保证用户看到「内置项可编辑」的
            // 一致视图；失败不阻断激活（下次保存会补写）。
            persistent.save(&data);
        }
        Arc::new(Self {
            data: RwLock::new(data),
            persistent,
        })
    }

    /// 装载已保存数据时的兼容处理：
    ///
    /// - 缺分类（旧版/手改数据）时补默认分类；
    /// - 常驻引擎超上限时按出现顺序截断（写路径另有严格校验，这里只兜底）。
    fn reconcile(mut data: AppData) -> AppData {
        if data.categories.is_empty() {
            data.categories = super::model::builtin_categories();
        }
        let mut seen_resident = 0usize;
        for engine in &mut data.engines {
            if engine.resident {
                if seen_resident >= super::model::RESIDENT_LIMIT {
                    engine.resident = false;
                }
                seen_resident += 1;
            }
        }
        data
    }

    /// 读取内存数据快照（回调式，避免克隆整份数据）。
    pub fn with<R>(&self, reader: impl FnOnce(&AppData) -> R) -> R {
        let guard = self.data.read().expect("web_favorite 数据锁中毒");
        reader(&guard)
    }

    /// 修改数据并持久化；`mutate` 返回 `Err` 则拒绝本次修改（内存也不动）。
    ///
    /// 先写内存再落库：持久层失败只记日志——内存态已更新，用户界面立刻
    /// 生效，下次修改会重试。
    pub fn update(
        &self,
        mutate: impl FnOnce(&mut AppData) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut guard = self.data.write().expect("web_favorite 数据锁中毒");
        mutate(&mut guard)?;
        if let Some(persistent) = self.persistent.as_ref() {
            persistent.save(&guard);
        }
        Ok(())
    }

    /// 是否接上了宿主持久层（只读诊断用）。
    pub fn is_persistent(&self) -> bool {
        self.persistent.is_some()
    }
}

/// 共享存储槽位：注册期构造（读默认数据），激活期装载真数据。
///
/// Provider 在注册阶段拿不到 `PluginContext`（宿主长期持有 Provider 实例），
/// 所以用 `OnceLock` 在激活时把真正的 [`Store`] 填进去；读取方在未激活时
/// 回退到内存默认数据，保证注册期快照不缺内容。
///
/// 同时记住 `<data_dir>/icons/` 路径（激活期从 `ctx.paths` 提取——
/// `PluginContext` 不能 Clone，激活结束后就没了），供图标解析使用。
#[derive(Default)]
pub struct StoreSlot {
    slot: std::sync::OnceLock<Arc<Store>>,
    icons_dir: std::sync::OnceLock<Option<std::path::PathBuf>>,
}

impl StoreSlot {
    /// 新建槽位（未激活态：读默认数据）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 激活时装载存储，并确保 `<data_dir>/icons/` 目录存在。
    pub fn activate(&self, ctx: &PluginContext) {
        let icons_dir = ctx
            .paths
            .data_dir(&ctx.plugin_id)
            .map(|dir| dir.join(super::icon_store::ICONS_DIR));
        if let Some(dir) = icons_dir.as_deref() {
            std::fs::create_dir_all(dir).ok();
        }
        let store = Store::init(ctx);
        let _ = self.icons_dir.set(icons_dir);
        let _ = self.slot.set(store);
    }

    /// 当前存储；未激活时返回内存默认数据存储。
    pub fn get(&self) -> Arc<Store> {
        self.slot.get().cloned().unwrap_or_else(Store::in_memory)
    }

    /// 图标目录；未激活或宿主没有 `data_dir` 时为 `None`（图标回退模板）。
    pub fn icons_dir(&self) -> Option<std::path::PathBuf> {
        self.icons_dir.get().cloned().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_falls_back_to_memory_defaults() {
        let slot = StoreSlot::new();
        let store = slot.get();
        assert!(!store.is_persistent());
        assert_eq!(store.with(|data| data.engines.len()), 5);
    }

    #[test]
    fn update_mutates_memory_and_rejects_on_error() {
        let store = Store::in_memory();
        store
            .update(|data| {
                data.engines[1].resident = true;
                Ok(())
            })
            .expect("修改成功");
        assert_eq!(store.with(|data| data.resident_count()), 2);
        // 出错时数据不变。
        assert!(store.update(|_| Err("不行".into())).is_err());
        assert_eq!(store.with(|data| data.resident_count()), 2);
    }

    #[test]
    fn init_persists_through_host_store() {
        let ctx = test_context(Arc::new(MemoryStore::default()));
        let store = Store::init(&ctx);
        assert!(store.is_persistent(), "宿主注入存储后应接上持久层");
        // 改动经宿主存储往返可见。
        store
            .update(|data| {
                data.sites[0].title = "改过的知乎".into();
                Ok(())
            })
            .expect("修改成功");
        let reloaded = Store::init(&ctx);
        assert_eq!(
            reloaded.with(|data| data.sites[0].title.clone()),
            "改过的知乎"
        );
    }

    #[test]
    fn host_store_failure_falls_back_to_defaults() {
        // 宿主存储里塞一份坏数据：解析失败应回退默认，且不 panic。
        let memory = Arc::new(MemoryStore::default());
        memory
            .set(
                super::super::PLUGIN_ID,
                DATA_KEY,
                &serde_json::json!({"engines": "坏了"}),
            )
            .expect("写入坏数据");
        let store = Store::init(&test_context(memory));
        assert_eq!(store.with(|data| data.engines.len()), 5);
    }

    /// 构造带内存存储的插件上下文。
    fn test_context(store: Arc<MemoryStore>) -> PluginContext {
        PluginContext::new(
            flick_domain::cancellation::uncancelable(),
            flick_domain::ConfigSnapshot::empty(),
            super::super::PLUGIN_ID,
            Arc::new(flick_domain::NoopPaths),
        )
        .with_data(store)
    }

    /// 单测用的内存插件存储。
    #[derive(Default)]
    struct MemoryStore {
        values: std::sync::Mutex<std::collections::HashMap<(String, String), Value>>,
    }

    impl PluginDataStore for MemoryStore {
        fn get(
            &self,
            plugin_id: &str,
            key: &str,
        ) -> Result<Option<Value>, flick_domain::plugin_data::PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .get(&(plugin_id.to_string(), key.to_string()))
                .cloned())
        }

        fn set(
            &self,
            plugin_id: &str,
            key: &str,
            value: &Value,
        ) -> Result<(), flick_domain::plugin_data::PluginDataError> {
            self.values
                .lock()
                .unwrap()
                .insert((plugin_id.to_string(), key.to_string()), value.clone());
            Ok(())
        }

        fn delete(
            &self,
            plugin_id: &str,
            key: &str,
        ) -> Result<bool, flick_domain::plugin_data::PluginDataError> {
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
        ) -> Result<Vec<(String, Value)>, flick_domain::plugin_data::PluginDataError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .iter()
                .filter(|((id, key), _)| id == plugin_id && key.starts_with(prefix))
                .map(|((_, key), value)| (key.clone(), value.clone()))
                .collect())
        }

        fn clear(
            &self,
            plugin_id: &str,
        ) -> Result<usize, flick_domain::plugin_data::PluginDataError> {
            let mut values = self.values.lock().unwrap();
            let before = values.len();
            values.retain(|(id, _), _| id != plugin_id);
            Ok(before - values.len())
        }
    }
}
