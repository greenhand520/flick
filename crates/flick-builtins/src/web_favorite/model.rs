//! 数据模型：引擎、网站、分类、图标与整体配置。
//!
//! 全部数据由插件自管（不再走 flick 的 settings 注册）：一份 [`AppData`]
//! 序列化成 JSON 存进 [`PluginDataStore`](flick_domain::plugin_data::PluginDataStore)
//! 的 `data` 键，由 [`super::store::Store`] 负责读写。
//!
//! 图标优先级：`icon` 字段为 [`Icon::Template`] 时用 [`super::icons`] 的
//! 模板 SVG 生成器按条目身份渲染；为 [`Icon::Custom`] 时指向用户挑选的
//! 图片文件（普通图片或 SVG 均可），渲染层按扩展名处理。



use serde::{Deserialize, Serialize};

/// 打开方式：目前只有「系统默认浏览器打开」。
///
/// 预留扩展（应用内打开等）时新增变体即可，序列化用小写蛇形名。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenMode {
    /// 用系统默认浏览器打开目标 URL。
    #[default]
    #[serde(rename = "system_default")]
    SystemDefault,
}

impl OpenMode {
    /// 展示名（管理界面用）。
    pub fn label(&self) -> &'static str {
        match self {
            Self::SystemDefault => "系统默认浏览器打开",
        }
    }
}

/// 图标来源：模板生成或用户自定义文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Icon {
    /// 用内置模板 SVG 生成（引擎彩色徽标 / 站点链接徽标 / 分类标签徽标）。
    #[default]
    Template,
    /// 用户指定的图标文件；普通图片（png/jpg/webp 等）或 SVG 均可。
    ///
    /// 存相对路径（相对插件数据目录 `icons/`），换机器/挪目录不断链。
    Custom {
        /// 相对 `icons/` 目录的文件名。
        file: String,
    },
}

/// 一个搜索引擎。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Engine {
    /// 稳定 id：内置项是短名（`google`），自定义项生成 `custom-<uuid 前缀>`。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 受管关键词（1–3 个）；输入首词命中即剥离并作为搜索词。
    pub keywords: Vec<String>,
    /// 搜索模板，`{query}` 会被替换为百分号编码后的查询词。
    pub template: String,
    /// 图标。
    #[serde(default)]
    pub icon: Icon,
    /// 是否常驻搜索（每次搜索都由 SearchProvider 返回）。
    #[serde(default)]
    pub resident: bool,
    /// 是否内置项：可编辑，不可删除。
    #[serde(default)]
    pub builtin: bool,
}

/// 一个收藏的网站。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    /// 稳定 id；自定义项生成 `custom-<uuid 前缀>`。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 首页地址。
    pub home: String,
    /// 站内搜索模板；`None` 表示只能打开首页。
    pub search: Option<String>,
    /// 图标。
    #[serde(default)]
    pub icon: Icon,
    /// 所属分类 id；不存在时按默认分类处理。
    #[serde(default)]
    pub category_id: Option<String>,
    /// 是否内置项：可编辑，不可删除。
    #[serde(default)]
    pub builtin: bool,
}

/// 一个网站分类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    /// 稳定 id；自定义项生成 `custom-<uuid 前缀>`。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 图标。
    #[serde(default)]
    pub icon: Icon,
    /// 是否内置项：默认分类不可删除。
    #[serde(default)]
    pub builtin: bool,
}

/// 插件整体配置（自管数据的根）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppData {
    /// 全部搜索引擎。
    pub engines: Vec<Engine>,
    /// 全部收藏网站。
    pub sites: Vec<Site>,
    /// 全部分类。
    pub categories: Vec<Category>,
    /// 全局设置（打开方式等）。
    pub settings: AppSettings,
}

/// 全局设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AppSettings {
    /// 打开方式；当前恒为系统默认浏览器。
    pub open_mode: OpenMode,
}

impl Default for AppData {
    fn default() -> Self {
        Self {
            engines: builtin_engines(),
            sites: builtin_sites(),
            categories: builtin_categories(),
            settings: AppSettings::default(),
        }
    }
}

impl AppData {
    /// 按 id 查引擎。
    pub fn engine(&self, id: &str) -> Option<&Engine> {
        self.engines.iter().find(|engine| engine.id == id)
    }

    /// 按 id 查网站。
    pub fn site(&self, id: &str) -> Option<&Site> {
        self.sites.iter().find(|site| site.id == id)
    }

    /// 按 id 查分类。
    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|c| c.id == id)
    }

    /// 默认分类 id（内置播种的第一项）。
    pub fn default_category_id(&self) -> &str {
        self.categories
            .first()
            .map(|c| c.id.as_str())
            .unwrap_or(DEFAULT_CATEGORY_ID)
    }

    /// 常驻引擎数量。
    pub fn resident_count(&self) -> usize {
        self.engines.iter().filter(|e| e.resident).count()
    }
}

/// 默认分类 id。
pub const DEFAULT_CATEGORY_ID: &str = "default";
/// 常驻引擎上限。
pub const RESIDENT_LIMIT: usize = 5;

/// 内置默认分类（不可删除）。
pub fn builtin_categories() -> Vec<Category> {
    vec![Category {
        id: DEFAULT_CATEGORY_ID.to_string(),
        title: "默认分类".to_string(),
        icon: Icon::Template,
        builtin: true,
    }]
}

/// 内置搜索引擎种子（可编辑，不可删除）。
pub fn builtin_engines() -> Vec<Engine> {
    vec![
        Engine {
            id: "google".into(),
            title: "Google".into(),
            keywords: vec!["谷歌".into(), "goo".into()],
            template: "https://www.google.com/search?q={query}".into(),
            icon: Icon::Template,
            resident: true,
            builtin: true,
        },
        Engine {
            id: "bing".into(),
            title: "必应".into(),
            keywords: vec!["必应".into()],
            template: "https://www.bing.com/search?q={query}".into(),
            icon: Icon::Template,
            resident: false,
            builtin: true,
        },
        Engine {
            id: "duckduckgo".into(),
            title: "DuckDuckGo".into(),
            keywords: vec!["duck".into(), "ddg".into()],
            template: "https://duckduckgo.com/?q={query}".into(),
            icon: Icon::Template,
            resident: false,
            builtin: true,
        },
        Engine {
            id: "github".into(),
            title: "GitHub".into(),
            keywords: vec!["gh".into()],
            template: "https://github.com/search?q={query}&type=repositories".into(),
            icon: Icon::Template,
            resident: false,
            builtin: true,
        },
        Engine {
            id: "zhihu".into(),
            title: "知乎".into(),
            keywords: vec!["知乎".into(), "zh".into()],
            template: "https://www.zhihu.com/search?type=content&q={query}".into(),
            icon: Icon::Template,
            resident: false,
            builtin: true,
        },
    ]
}

/// 内置网站种子（可编辑，不可删除），全部归属默认分类。
pub fn builtin_sites() -> Vec<Site> {
    vec![
        Site {
            id: "zhihu".into(),
            title: "知乎".into(),
            home: "https://www.zhihu.com/".into(),
            search: Some("https://www.zhihu.com/search?type=content&q={query}".into()),
            icon: Icon::Template,
            category_id: Some(DEFAULT_CATEGORY_ID.into()),
            builtin: true,
        },
        Site {
            id: "cnki".into(),
            title: "知网".into(),
            home: "https://www.cnki.net/".into(),
            search: None,
            icon: Icon::Template,
            category_id: Some(DEFAULT_CATEGORY_ID.into()),
            builtin: true,
        },
        Site {
            id: "dxy".into(),
            title: "丁香园".into(),
            home: "https://www.dxy.cn/".into(),
            search: None,
            icon: Icon::Template,
            category_id: Some(DEFAULT_CATEGORY_ID.into()),
            builtin: true,
        },
        Site {
            id: "bilibili".into(),
            title: "bilibili".into(),
            home: "https://www.bilibili.com/".into(),
            search: Some("https://search.bilibili.com/all?keyword={query}".into()),
            icon: Icon::Template,
            category_id: Some(DEFAULT_CATEGORY_ID.into()),
            builtin: true,
        },
        Site {
            id: "processon".into(),
            title: "ProcessOn".into(),
            home: "https://www.processon.com/".into(),
            search: None,
            icon: Icon::Template,
            category_id: Some(DEFAULT_CATEGORY_ID.into()),
            builtin: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_data_seeds_builtins() {
        let data = AppData::default();
        assert_eq!(data.engines.len(), 5);
        assert_eq!(data.sites.len(), 5);
        assert_eq!(data.categories.len(), 1);
        assert_eq!(data.default_category_id(), DEFAULT_CATEGORY_ID);
        // 默认只 Google 常驻。
        assert_eq!(data.resident_count(), 1);
        assert!(data.engines.iter().all(|e| e.builtin));
        assert!(data.sites.iter().all(|s| s.builtin));
    }

    #[test]
    fn appdata_roundtrips_through_json() {
        let data = AppData::default();
        let json = serde_json::to_string(&data).expect("序列化");
        let back: AppData = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, data);
        // 全字段显式，无遗漏依赖默认值。
        assert!(json.contains("open_mode"));
        assert!(json.contains("category_id"));
    }

    #[test]
    fn open_mode_label() {
        assert_eq!(OpenMode::default().label(), "系统默认浏览器打开");
    }
}
