//! 文件类型：左侧「文件类型」栏的数据，按扩展名判定，支持增删改并持久化。
//!
//! 与「网页收藏」同思路，数据自管：整份类型列表序列化成 JSON，经宿主的
//! [`PluginDataStore`] 落到插件数据库（键 [`FILE_TYPE_KEY`]）；界面改动即时
//! 对搜索 Provider 生效（进程内同一个 [`TypeStoreSlot`]）。

use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use flick_domain::PluginContext;
use flick_domain::plugin_data::PluginDataStore;

use super::PLUGIN_ID;

/// 插件数据键。
pub const FILE_TYPE_KEY: &str = "file_search.types";

/// 「全部」栏的虚拟 id（不对应任何类型）。
pub const ALL_TYPE_ID: &str = "all";

/// 文件夹类型的保留 id：由 `is_dir` 判定，不用扩展名。
pub const FILE_MANAGER_TYPE_ID: &str = "folder";

/// 未知扩展名的归类 id。
pub const OTHER_TYPE_ID: &str = "other";

/// 一个文件类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileType {
    /// 稳定 id。
    pub id: String,
    /// 显示名（左侧栏）。
    pub name: String,
    /// 扩展名集合（小写、不带点）；文件夹类为空。
    #[serde(default)]
    pub exts: Vec<String>,
    /// 内置项：可编辑，不可删除。
    #[serde(default)]
    pub builtin: bool,
}

impl FileType {
    /// 是否匹配给定文件名（大小写不敏感）。
    pub fn matches(&self, name: &str) -> bool {
        let Some(ext) = extension_of(name) else {
            return false;
        };
        self.exts
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&ext))
    }

    /// 是否是「文件夹」类型。
    pub fn is_folder(&self) -> bool {
        self.id == FILE_MANAGER_TYPE_ID
    }
}

/// 取文件名的小写扩展名（不含点）。
pub fn extension_of(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

/// 文件夹类型（内置，排第一）。
fn folder_type() -> FileType {
    FileType {
        id: FILE_MANAGER_TYPE_ID.into(),
        name: "文件夹".into(),
        exts: vec![],
        builtin: true,
    }
}

/// 内置类型表；顺序即界面顺序。
pub fn builtin_types() -> Vec<FileType> {
    let t = |id: &str, name: &str, exts: &[&str]| FileType {
        id: id.into(),
        name: name.into(),
        exts: exts.iter().map(|ext| ext.to_string()).collect(),
        builtin: true,
    };
    vec![
        folder_type(),
        t(
            "excel",
            "EXCEL",
            &["xls", "xlsx", "xlsm", "xlsb", "csv", "ods", "numbers"],
        ),
        t(
            "word",
            "WORD",
            &["doc", "docx", "docm", "odt", "rtf", "pages"],
        ),
        t("ppt", "PPT", &["ppt", "pptx", "pptm", "odp", "key"]),
        t("pdf", "PDF", &["pdf"]),
        t(
            "image",
            "图片",
            &[
                "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "tif", "tiff", "heic",
                "avif",
            ],
        ),
        t(
            "video",
            "视频",
            &[
                "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "ts", "mpg", "mpeg",
            ],
        ),
        t(
            "audio",
            "音频",
            &[
                "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "ape",
            ],
        ),
        t(
            "archive",
            "压缩文件",
            &[
                "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "tgz", "iso", "cab",
            ],
        ),
        t(
            "code",
            "代码",
            &[
                "rs", "c", "h", "cpp", "hpp", "cc", "cs", "go", "java", "kt", "py", "js", "jsx",
                "ts", "tsx", "rb", "php", "sh", "bash", "zsh", "lua", "swift", "scala", "html",
                "css", "scss", "less", "vue", "svelte", "sql", "toml", "yaml", "yml", "json",
                "xml", "nix", "dart",
            ],
        ),
        t(
            "text",
            "文本",
            &[
                "txt", "md", "markdown", "log", "ini", "cfg", "conf", "rst", "org", "tex",
            ],
        ),
    ]
}

/// 按文件名推断类型 id；未匹配任何内置类型时为 [`OTHER_TYPE_ID`]。
///
/// 这是「内置类型」的静态判定，不读配置，只用于生成默认配置与自测；
/// 实际归类请用 [`detect_type`] / [`classify`]。
pub fn type_id_for_name(name: &str) -> &'static str {
    let Some(ext) = extension_of(name) else {
        return OTHER_TYPE_ID;
    };
    BUILTIN_EXT_TABLE
        .iter()
        .find(|(_, exts)| exts.contains(&ext.as_str()))
        .map(|(id, _)| *id)
        .unwrap_or(OTHER_TYPE_ID)
}

/// 内置「扩展名 → 类型 id」静态表（与 [`builtin_types`] 保持一致）。
static BUILTIN_EXT_TABLE: &[(&str, &[&str])] = &[
    (
        "excel",
        &["xls", "xlsx", "xlsm", "xlsb", "csv", "ods", "numbers"],
    ),
    ("word", &["doc", "docx", "docm", "odt", "rtf", "pages"]),
    ("ppt", &["ppt", "pptx", "pptm", "odp", "key"]),
    ("pdf", &["pdf"]),
    (
        "image",
        &[
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "tif", "tiff", "heic", "avif",
        ],
    ),
    (
        "video",
        &[
            "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "ts", "mpg", "mpeg",
        ],
    ),
    (
        "audio",
        &[
            "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "ape",
        ],
    ),
    (
        "archive",
        &[
            "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "tgz", "iso", "cab",
        ],
    ),
    (
        "code",
        &[
            "rs", "c", "h", "cpp", "hpp", "cc", "cs", "go", "java", "kt", "py", "js", "jsx", "ts",
            "tsx", "rb", "php", "sh", "bash", "zsh", "lua", "swift", "scala", "html", "css",
            "scss", "less", "vue", "svelte", "sql", "toml", "yaml", "yml", "json", "xml", "nix",
            "dart",
        ],
    ),
    (
        "text",
        &[
            "txt", "md", "markdown", "log", "ini", "cfg", "conf", "rst", "org", "tex",
        ],
    ),
];

/// 把用户输入的扩展名列表（`txt, md` / `.txt .md`）规范化。
pub fn normalize_exts(raw: &str) -> Vec<String> {
    let mut exts: Vec<String> = Vec::new();
    for part in raw.split([',', '，', ';', ' ', '\t', '\n']) {
        let ext = part
            .trim()
            .trim_start_matches('*')
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if !ext.is_empty() && !exts.contains(&ext) {
            exts.push(ext);
        }
    }
    exts
}

/// 一段文字属于哪个类型（以**当前配置**为准）。
///
/// 配置才是用户最终意图：把 `heic` 从「图片」里删掉后就不该再算图片，
/// 把 `epub` 加进自定义类型后就该算进去。内置表只在
/// [`type_id_for_name`] 生成默认配置时使用，这里不再参与判定。
pub fn detect_type<'a>(name: &str, types: &'a [FileType]) -> Option<&'a FileType> {
    types.iter().find(|t| !t.is_folder() && t.matches(name))
}

/// 命中所属的筛选类型：文件夹按 `is_dir`，文件按扩展名（见 [`detect_type`]）。
pub fn classify<'a>(name: &str, is_dir: bool, types: &'a [FileType]) -> Option<&'a FileType> {
    if is_dir {
        return types.iter().find(|t| t.is_folder());
    }
    detect_type(name, types)
}

/// 类型配置（整份序列化）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeConfig {
    /// 全部类型，顺序即界面顺序。
    pub types: Vec<FileType>,
}

impl TypeConfig {
    /// 内置默认配置。
    pub fn defaults() -> Self {
        Self {
            types: builtin_types(),
        }
    }

    /// 补齐默认值：缺文件夹时补回；去重 id。
    pub fn reconcile(mut self) -> Self {
        if !self.types.iter().any(FileType::is_folder) {
            self.types.insert(0, folder_type());
        }
        let mut seen = std::collections::HashSet::new();
        self.types
            .retain(|t| !t.id.is_empty() && seen.insert(t.id.clone()));
        self
    }

    /// 按 id 查找。
    pub fn get(&self, id: &str) -> Option<&FileType> {
        self.types.iter().find(|t| t.id == id)
    }
}

/// 类型配置存储（内存 + 宿主持久化）。
pub struct TypeStore {
    /// 当前配置。
    config: RwLock<TypeConfig>,
    /// 持久化句柄；`None` 表示纯内存（宿主未注入存储）。
    persistent: Option<(Arc<dyn PluginDataStore>, String)>,
}

impl TypeStore {
    /// 纯内存存储（测试 / 未激活时）。
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self {
            config: RwLock::new(TypeConfig::defaults()),
            persistent: None,
        })
    }

    /// 从宿主存储装载；失败只记日志并退回默认。
    pub fn init(ctx: &PluginContext) -> Arc<Self> {
        let Some(store) = ctx.data_store().ok() else {
            tracing::debug!("file_search: no plugin data store, type config is memory-only");
            return Self::in_memory();
        };
        let loaded = match store.get(PLUGIN_ID, FILE_TYPE_KEY) {
            Ok(Some(value)) => serde_json::from_value::<TypeConfig>(value)
                .map(TypeConfig::reconcile)
                .map_err(|error| error.to_string()),
            Ok(None) => Err("no saved type config".to_string()),
            Err(error) => Err(error.to_string()),
        };
        let config = match loaded {
            Ok(config) => config,
            Err(reason) => {
                tracing::debug!(%reason, "file_search: seed default type config");
                TypeConfig::defaults()
            }
        };
        if let Err(error) = store.set(
            PLUGIN_ID,
            FILE_TYPE_KEY,
            &serde_json::to_value(&config).unwrap_or_default(),
        ) {
            tracing::warn!(%error, "file_search: persist default type config failed");
        }
        Arc::new(Self {
            config: RwLock::new(config),
            persistent: Some((Arc::clone(store), PLUGIN_ID.to_string())),
        })
    }

    /// 只读访问配置。
    pub fn with<R>(&self, reader: impl FnOnce(&TypeConfig) -> R) -> R {
        reader(
            &self
                .config
                .read()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    /// 当前全部类型（克隆）。
    pub fn types(&self) -> Vec<FileType> {
        self.with(|config| config.types.clone())
    }

    /// 按 id 查找类型。
    pub fn get(&self, id: &str) -> Option<FileType> {
        self.with(|config| config.get(id).cloned())
    }

    /// 修改并落库；失败时内存状态不变。
    pub fn update(
        &self,
        mutate: impl FnOnce(&mut TypeConfig) -> Result<(), String>,
    ) -> Result<(), String> {
        let committed = {
            let mut guard = self
                .config
                .write()
                .unwrap_or_else(|poison| poison.into_inner());
            let mut next = guard.clone();
            mutate(&mut next)?;
            *guard = next.clone();
            next
        };
        if let Some((store, plugin_id)) = &self.persistent {
            let value = serde_json::to_value(committed)
                .map_err(|error| format!("序列化文件类型失败：{error}"))?;
            if let Err(error) = store.set(plugin_id, FILE_TYPE_KEY, &value) {
                tracing::warn!(%error, "file_search: persist type config failed");
            }
        }
        Ok(())
    }

    /// 新增类型。
    pub fn add(&self, name: &str, exts_raw: &str) -> Result<FileType, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("类型名称不能为空".into());
        }
        let exts = normalize_exts(exts_raw);
        if exts.is_empty() {
            return Err("至少需要一个扩展名".into());
        }
        let suffix: String = flick_domain::InvocationId::new()
            .to_string()
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(12)
            .collect();
        let created = FileType {
            id: format!("custom-{suffix}"),
            name: name.clone(),
            exts: exts.clone(),
            builtin: false,
        };
        let created_for_store = created.clone();
        self.update(move |config| {
            if config
                .types
                .iter()
                .any(|t| t.name.eq_ignore_ascii_case(&name))
            {
                return Err(format!("已存在同名类型「{name}」"));
            }
            config.types.push(created_for_store);
            Ok(())
        })?;
        Ok(created)
    }

    /// 修改名称与扩展名。
    pub fn edit(&self, id: &str, name: &str, exts_raw: &str) -> Result<(), String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("类型名称不能为空".into());
        }
        let id = id.to_string();
        let is_folder = id == FILE_MANAGER_TYPE_ID;
        let exts = normalize_exts(exts_raw);
        if !is_folder && exts.is_empty() {
            return Err("至少需要一个扩展名".into());
        }
        self.update(move |config| {
            let position = config
                .types
                .iter()
                .position(|t| t.id == id)
                .ok_or_else(|| "类型不存在".to_string())?;
            if config
                .types
                .iter()
                .any(|t| t.id != id && t.name.eq_ignore_ascii_case(&name))
            {
                return Err(format!("已存在同名类型「{name}」"));
            }
            let target = &mut config.types[position];
            target.name = name;
            if !is_folder {
                target.exts = exts;
            }
            Ok(())
        })
    }

    /// 删除类型；文件夹类型不可删。
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if id == FILE_MANAGER_TYPE_ID {
            return Err("「文件夹」是保留类型，不能删除".into());
        }
        let id = id.to_string();
        self.update(move |config| {
            let before = config.types.len();
            config.types.retain(|t| t.id != id);
            if config.types.len() == before {
                return Err("类型不存在".into());
            }
            Ok(())
        })
    }

    /// 是否接到宿主存储。
    pub fn is_persistent(&self) -> bool {
        self.persistent.is_some()
    }
}

/// 进程级类型存储槽位：激活前是内存默认值，激活后装载真数据。
pub struct TypeStoreSlot {
    /// 存储实例。
    slot: OnceLock<Arc<TypeStore>>,
}

impl TypeStoreSlot {
    /// 新建空槽位。
    pub fn new() -> Self {
        Self {
            slot: OnceLock::new(),
        }
    }

    /// 按宿主上下文装载；已装载则忽略。
    pub fn activate(&self, ctx: &PluginContext) {
        let _ = self.slot.set(TypeStore::init(ctx));
    }

    /// 取存储；未激活时退回内存默认值。
    pub fn get(&self) -> Arc<TypeStore> {
        self.slot
            .get()
            .cloned()
            .unwrap_or_else(TypeStore::in_memory)
    }
}

impl Default for TypeStoreSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// 进程级共享的类型存储槽位（GUI 与 Provider 共用）。
pub fn shared_types() -> Arc<TypeStoreSlot> {
    static SHARED: OnceLock<Arc<TypeStoreSlot>> = OnceLock::new();
    SHARED
        .get_or_init(|| Arc::new(TypeStoreSlot::new()))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_table_matches_type_list() {
        for ty in builtin_types() {
            if ty.is_folder() {
                continue;
            }
            let (_, exts) = BUILTIN_EXT_TABLE
                .iter()
                .find(|(id, _)| *id == ty.id)
                .expect("表里应有该类型");
            assert_eq!(
                normalized(&ty.exts),
                normalized(&exts.iter().map(|e| e.to_string()).collect::<Vec<_>>()),
                "类型 {} 的扩展名表应与静态表一致",
                ty.id
            );
        }
    }

    fn normalized(exts: &[String]) -> Vec<String> {
        let mut list: Vec<String> = exts.iter().map(|e| e.to_ascii_lowercase()).collect();
        list.sort();
        list
    }

    #[test]
    fn type_inference_uses_extension() {
        assert_eq!(type_id_for_name("报告.PDF"), "pdf");
        assert_eq!(type_id_for_name("a.xlsx"), "excel");
        assert_eq!(type_id_for_name("main.rs"), "code");
        assert_eq!(type_id_for_name("README"), "other");
        assert_eq!(type_id_for_name(".bashrc"), "other");
    }

    #[test]
    fn detect_type_prefers_config() {
        let mut types = builtin_types();
        types.push(FileType {
            id: "ebook".into(),
            name: "电子书".into(),
            exts: vec!["epub".into()],
            builtin: false,
        });
        let found = classify("小说.epub", false, &types).expect("命中自定义类型");
        assert_eq!(found.id, "ebook");
        // 内置扩展名仍按配置归类。
        assert_eq!(
            detect_type("报告.PDF", &types).map(|t| t.id.as_str()),
            Some("pdf")
        );
        // 从「图片」里删掉 heic 后不再算图片。
        types
            .iter_mut()
            .find(|t| t.id == "image")
            .unwrap()
            .exts
            .retain(|e| e != "heic");
        assert!(detect_type("a.heic", &types).is_none());
        // 从配置里删掉整个类型后也不再命中。
        types.retain(|t| t.id != "excel");
        assert!(detect_type("a.xlsx", &types).is_none());
        assert!(classify("任意目录", true, &types).is_some_and(FileType::is_folder));
    }

    #[test]
    fn normalize_exts_accepts_loose_input() {
        assert_eq!(normalize_exts("txt, .MD  ,*.log"), vec!["txt", "md", "log"]);
        assert!(normalize_exts(" , ").is_empty());
    }

    #[test]
    fn store_add_edit_remove() {
        let store = TypeStore::in_memory();
        let created = store.add("电子书", "epub, mobi").expect("add");
        assert!(created.id.starts_with("custom-"));
        assert_eq!(store.get(&created.id).unwrap().exts, vec!["epub", "mobi"]);

        store.edit(&created.id, "电子书", "azw3").expect("edit");
        assert_eq!(store.get(&created.id).unwrap().exts, vec!["azw3"]);

        assert!(store.add("电子书", "pdf").is_err(), "同名类型被拒绝");
        assert!(store.remove(FILE_MANAGER_TYPE_ID).is_err(), "文件夹不可删");
        store.remove(&created.id).expect("remove");
        assert!(store.get(&created.id).is_none());
    }

    #[test]
    fn reconcile_restores_folder_and_drops_duplicates() {
        let config = TypeConfig {
            types: vec![
                FileType {
                    id: "a".into(),
                    name: "A".into(),
                    exts: vec!["a".into()],
                    builtin: false,
                },
                FileType {
                    id: "a".into(),
                    name: "A2".into(),
                    exts: vec!["a".into()],
                    builtin: false,
                },
            ],
        }
        .reconcile();
        assert_eq!(config.types.len(), 2);
        assert!(config.types[0].is_folder());
    }
}
