//! 插件自管数据存储：按数据段分别存进宿主提供的插件数据库，内存缓存供高频读取。
//!
//! 需求（6）：数据管理由插件自己实现——插件不再向 flick 注册 settings 声明，
//! 但持久化交给宿主注入的 [`PluginDataStore`]（`flick-data` 的 SQLite 实现，
//! daemon 启动时注入），插件只认这个 trait。
//!
//! 存储布局按数据段拆成四个键（[`ENGINES_KEY`] / [`SITES_KEY`] /
//! [`CATEGORIES_KEY`] / [`SETTINGS_KEY`]），各自存一份 JSON 数组或对象：
//! 改一个引擎只重写 `engines`，不会把整份配置连同其它段一起搬运，出错时
//! 也只污染一段。装载时每段独立解析——某段坏了只回退该段默认值。
//!
//! 图标例外：自定义图标的**字节**不能塞进 JSON（渲染位图要真实文件路径），
//! 所以图标文件仍落在插件数据目录 `<data_dir>/icons/`，由
//! [`super::icon_store`] 管理；JSON 里只存文件名。
//!
//! 结构：[`Store`] = 内存态 `RwLock<AppData>` + 可选的宿主存储句柄。激活时
//! [`Store::init`] 从存储装载（缺段时播种内置数据），此后动作与 Provider
//! 走 [`Store::with`] 读内存，管理界面走 [`Store::update`] 写内存并回写
//! 变化的段。没有注入存储（单测/无宿主）时退化为纯内存，功能不受影响。

use std::sync::{Arc, RwLock};

use flick_domain::PluginContext;
use flick_domain::plugin_data::PluginDataStore;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::model::{AppData, AppSettings, Category, Engine, Site};

/// 搜索引擎列表在插件命名空间里的键名。
pub const ENGINES_KEY: &str = "engines";
/// 收藏网站在插件命名空间里的键名。
pub const SITES_KEY: &str = "sites";
/// 分类在插件命名空间里的键名。
pub const CATEGORIES_KEY: &str = "categories";
/// 全局设置在插件命名空间里的键名。
pub const SETTINGS_KEY: &str = "settings";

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
    /// 读一段数据；不存在或解析失败返回 `None`。
    fn load<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let value = match self.store.get(&self.plugin_id, key) {
            Ok(value) => value?,
            Err(error) => {
                tracing::warn!(%error, key, "web_favorite 读取自管数据失败");
                return None;
            }
        };
        match serde_json::from_value::<T>(value) {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                tracing::warn!(%error, key, "web_favorite 解析自管数据失败，改用默认值");
                None
            }
        }
    }

    /// 写一段数据；失败只记日志（内存态已更新，下次保存会重试）。
    fn save<T: Serialize>(&self, key: &str, value: &T) {
        let value = match serde_json::to_value(value) {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(%error, key, "web_favorite 序列化自管数据失败");
                return;
            }
        };
        if let Err(error) = self.store.set(&self.plugin_id, key, &value) {
            tracing::warn!(%error, key, "web_favorite 写入自管数据失败");
        }
    }

    /// 分段装载：某段**没有对应的键**时认为该段是首次使用，播种内置数据并立即写库。
    ///
    /// 键存在就原样使用，哪怕值是 `[]`——那说明用户把内置项都删了，属于用户
    /// 意图，绝不回写播种（否则每次启动都会把删掉的东西复活）。
    fn load_app_data(&self) -> AppData {
        let engines = match self.load::<Vec<Engine>>(ENGINES_KEY) {
            Some(engines) => engines,
            None => {
                let engines = super::model::builtin_engines();
                self.save(ENGINES_KEY, &engines);
                engines
            }
        };
        let sites = match self.load::<Vec<Site>>(SITES_KEY) {
            Some(sites) => sites,
            None => {
                let sites = super::model::builtin_sites();
                self.save(SITES_KEY, &sites);
                sites
            }
        };
        let categories = match self.load::<Vec<Category>>(CATEGORIES_KEY) {
            Some(categories) => categories,
            None => {
                let categories = super::model::builtin_categories();
                self.save(CATEGORIES_KEY, &categories);
                categories
            }
        };
        let settings = match self.load::<AppSettings>(SETTINGS_KEY) {
            Some(settings) => settings,
            None => {
                let settings = AppSettings::default();
                self.save(SETTINGS_KEY, &settings);
                settings
            }
        };
        AppData {
            engines,
            sites,
            categories,
            settings,
        }
    }

    /// 只回写与 `before` 不同的段。
    fn save_changed(&self, before: &AppData, after: &AppData) {
        if before.engines != after.engines {
            self.save(ENGINES_KEY, &after.engines);
        }
        if before.sites != after.sites {
            self.save(SITES_KEY, &after.sites);
        }
        if before.categories != after.categories {
            self.save(CATEGORIES_KEY, &after.categories);
        }
        if before.settings != after.settings {
            self.save(SETTINGS_KEY, &after.settings);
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

    /// 激活期初始化：从宿主存储分段装载。
    ///
    /// 播种规则：某段**没有对应的键**才算首次启动，此时写入内置数据；键存在
    /// 就按存储里的内容用，哪怕里面是空列表——那代表用户主动清空，不再回填。
    /// 存储不可用（无宿主）时直接用内置默认值，只活在内存里。
    pub fn init(ctx: &PluginContext) -> Arc<Self> {
        let persistent = ctx.data_store().ok().map(|store| Persistent {
            store: Arc::clone(store),
            plugin_id: ctx.plugin_id.clone(),
        });
        let data = match persistent.as_ref() {
            Some(persistent) => Self::reconcile(persistent.load_app_data()),
            None => AppData::default(),
        };
        Arc::new(Self {
            data: RwLock::new(data),
            persistent,
        })
    }

    /// 装载已保存数据时的兜底校正：常驻引擎超上限时按出现顺序截断
    /// （写路径另有严格校验，这里只防手改数据绕过限制）。
    fn reconcile(mut data: AppData) -> AppData {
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

    /// 修改数据并持久化；`mutate` 返回 `Err` 则整体作废（内存也不动）。
    ///
    /// 改动先落在副本上，成功才换进内存并只回写变化的段：持久层失败只记
    /// 日志——内存态已更新，用户界面立刻生效，下次修改会重试。
    pub fn update(
        &self,
        mutate: impl FnOnce(&mut AppData) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut guard = self.data.write().expect("web_favorite 数据锁中毒");
        let before = guard.clone();
        let mut draft = guard.clone();
        mutate(&mut draft)?;
        *guard = draft;
        if let Some(persistent) = self.persistent.as_ref() {
            persistent.save_changed(&before, &guard);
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
/// 同时记住 `<data_dir>/icons/` 与 `<tmp_dir>/icons/` 路径（激活期从
/// `ctx.paths` 提取——`PluginContext` 不能 Clone，激活结束后就没了）：
/// 前者存正式图标，后者给新增表单暂存候选图标，确认后再转正。
#[derive(Default)]
pub struct StoreSlot {
    slot: std::sync::OnceLock<Arc<Store>>,
    icons_dir: std::sync::OnceLock<Option<std::path::PathBuf>>,
    tmp_icons_dir: std::sync::OnceLock<Option<std::path::PathBuf>>,
}

impl StoreSlot {
    /// 新建槽位（未激活态：读默认数据）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 激活时装载存储，并确保图标目录存在。
    pub fn activate(&self, ctx: &PluginContext) {
        let icons_dir = ctx
            .paths
            .data_dir(&ctx.plugin_id)
            .map(|dir| dir.join(super::icon_store::ICONS_DIR));
        if let Some(dir) = icons_dir.as_deref() {
            std::fs::create_dir_all(dir).ok();
        }
        let tmp_icons_dir = ctx
            .paths
            .tmp_dir(&ctx.plugin_id)
            .map(|dir| dir.join(super::icon_store::ICONS_DIR));
        if let Some(dir) = tmp_icons_dir.as_deref() {
            std::fs::create_dir_all(dir).ok();
        }
        let store = Store::init(ctx);
        let _ = self.icons_dir.set(icons_dir);
        let _ = self.tmp_icons_dir.set(tmp_icons_dir);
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

    /// 测试专用：直接塞一个内存存储（未激活态每次 `get` 都会新建存储，
    /// 测试要跨调用共享状态就得先固定住）。
    #[cfg(test)]
    pub fn set_memory_for_test(&self, store: Arc<Store>) {
        let _ = self.slot.set(store);
    }

    /// 新增表单暂存图标的目录（运行目录下）；没有时暂存不可用。
    pub fn tmp_icons_dir(&self) -> Option<std::path::PathBuf> {
        self.tmp_icons_dir.get().cloned().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn slot_falls_back_to_memory_defaults() {
        let slot = StoreSlot::new();
        let store = slot.get();
        assert!(!store.is_persistent());
        assert_eq!(store.with(|data| data.engines.len()), 4);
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
        // 出错时整次修改作废，连已经写进缓存的字段也要还原。
        assert!(
            store
                .update(|data| {
                    data.engines[1].title = "不该留下".into();
                    Err("不行".into())
                })
                .is_err()
        );
        assert_eq!(store.with(|data| data.resident_count()), 2);
        assert_ne!(store.with(|data| data.engines[1].title.clone()), "不该留下");
    }

    #[test]
    fn init_persists_each_section_under_its_own_key() {
        let memory = Arc::new(MemoryStore::default());
        let ctx = test_context(memory.clone());
        let store = Store::init(&ctx);
        assert!(store.is_persistent(), "宿主注入存储后应接上持久层");

        for key in [ENGINES_KEY, SITES_KEY, CATEGORIES_KEY, SETTINGS_KEY] {
            let value = memory.get(super::super::PLUGIN_ID, key).expect("读段成功");
            assert!(value.is_some(), "{key} 应单独成键");
        }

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
        // 四段都完整时再次装载不应产生任何写入。
        memory.forget_writes();
        let _ = Store::init(&ctx);
        assert!(memory.written_keys().is_empty(), "完整装载不该重复落库");
    }

    #[test]
    fn update_rewrites_only_changed_sections() {
        let memory = Arc::new(MemoryStore::default());
        let store = Store::init(&test_context(memory.clone()));
        memory.forget_writes();
        store
            .update(|data| {
                data.sites[0].title = "只改网站".into();
                Ok(())
            })
            .expect("修改成功");
        assert_eq!(memory.written_keys(), vec![SITES_KEY.to_string()]);
    }

    #[test]
    fn init_seeds_builtins_when_keys_are_absent() {
        let memory = Arc::new(MemoryStore::default());
        let store = Store::init(&test_context(memory.clone()));
        assert!(store.is_persistent());
        // 首启：四段都没有键，应把内置数据写进库。
        assert_eq!(
            memory.written_keys(),
            vec![
                CATEGORIES_KEY.to_string(),
                ENGINES_KEY.to_string(),
                SETTINGS_KEY.to_string(),
                SITES_KEY.to_string(),
            ]
        );
        assert_eq!(store.with(|data| data.engines.len()), 4);
        assert_eq!(store.with(|data| data.sites.len()), 5);
        assert_eq!(store.with(|data| data.categories.len()), 1);
    }

    #[test]
    fn empty_sections_are_kept_as_is() {
        // 键存在但值是空列表：用户把内置项删光了，属于用户意图，绝不回填。
        let memory = Arc::new(MemoryStore::default());
        let plugin_id = super::super::PLUGIN_ID;
        for key in [ENGINES_KEY, SITES_KEY, CATEGORIES_KEY] {
            memory
                .set(plugin_id, key, &serde_json::json!([]))
                .expect("写入空段");
        }
        memory.forget_writes();
        let store = Store::init(&test_context(memory.clone()));
        assert!(store.with(|data| data.engines.is_empty()));
        assert!(store.with(|data| data.sites.is_empty()));
        assert!(store.with(|data| data.categories.is_empty()));
        // 只有缺失的 settings 段被播种，其它段不重写。
        assert_eq!(memory.written_keys(), vec![SETTINGS_KEY.to_string()]);
    }

    #[test]
    fn broken_section_falls_back_to_defaults_and_keeps_others() {
        let memory = Arc::new(MemoryStore::default());
        // 引擎段落坏掉，网站段正常：只回退引擎，站点保留。
        memory
            .set(
                super::super::PLUGIN_ID,
                ENGINES_KEY,
                &serde_json::json!("坏了"),
            )
            .expect("写入坏数据");
        memory
            .set(
                super::super::PLUGIN_ID,
                SITES_KEY,
                &serde_json::to_value({
                    let mut sites = super::super::model::builtin_sites();
                    sites[0].title = "留住的知乎".into();
                    sites
                })
                .expect("序列化站点"),
            )
            .expect("写入站点");
        let store = Store::init(&test_context(memory));
        assert_eq!(store.with(|data| data.engines.len()), 4);
        assert_eq!(store.with(|data| data.sites[0].title.clone()), "留住的知乎");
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

    /// 单测用的内存插件存储，额外记录写入过的键名。
    #[derive(Default)]
    struct MemoryStore {
        values: std::sync::Mutex<std::collections::HashMap<(String, String), Value>>,
        writes: std::sync::Mutex<Vec<String>>,
    }

    impl MemoryStore {
        fn forget_writes(&self) {
            self.writes.lock().unwrap().clear();
        }

        fn written_keys(&self) -> Vec<String> {
            let mut keys = self.writes.lock().unwrap().clone();
            keys.sort();
            keys
        }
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
            self.writes.lock().unwrap().push(key.to_string());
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
