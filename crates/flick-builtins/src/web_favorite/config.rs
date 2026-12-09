//! 内置搜索引擎与网站表、设置键，以及 URL 模板渲染。
//!
//! 内置项是常量表；用户可在设置里逐个覆盖模板/网址（`engine_<id>` /
//! `site_<id>`），也可用 `custom_engines` / `custom_sites` 追加自定义项。
//! 全部解析都是纯函数，读的是调用方传入的设置快照——Provider 在注册阶段
//! 拿不到设置服务，只有每次查询时才有快照。

use flick_domain::{ConfigSnapshot, IconRef, SettingDecl, SettingKind, SettingValue};

/// 引擎模板覆盖键前缀：`engine_google`。
pub const ENGINE_KEY_PREFIX: &str = "engine_";
/// 站点网址覆盖键前缀：`site_zhihu`。
pub const SITE_KEY_PREFIX: &str = "site_";
/// 有输入时是否仍列出全部引擎。
pub const ENGINES_PINNED_KEY: &str = "engines_pinned";
/// 自定义引擎列表（JSON 数组，元素形如 `{"title":…, "template":…}`）。
pub const CUSTOM_ENGINES_KEY: &str = "custom_engines";
/// 自定义网站列表（JSON 数组，元素形如 `{"title":…, "url":…, "search":…}`）。
pub const CUSTOM_SITES_KEY: &str = "custom_sites";

/// 模板里代表查询词占位符。
const QUERY_PLACEHOLDER: &str = "{query}";

/// 一个搜索引擎。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    /// 稳定 id：内置项是短名（`google`），自定义项是 `custom-<序号>`。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 搜索模板，`{query}` 会被替换为百分号编码后的查询词。
    pub template: String,
    /// 徽标底色；`None` 用中性色。
    pub color: Option<&'static str>,
    /// 受管关键词（1–3 个）；输入首词命中即剥离并作为搜索词。
    pub keywords: Vec<String>,
}

impl Engine {
    /// 该引擎的搜索 URL；模板不含 `{query}` 时原样返回。
    pub fn url_for(&self, query: &str) -> String {
        render_template(&self.template, query)
    }

    /// 作用域图标：品牌底色的圆形放大镜徽标（内联 SVG，无外部依赖）。
    pub fn icon(&self) -> IconRef {
        IconRef::Svg(badge_svg(self.color.unwrap_or(NEUTRAL_COLOR)))
    }
}

/// 一个网站入口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// 稳定 id；自定义项是 `custom-<序号>`。
    pub id: String,
    /// 展示名称。
    pub title: String,
    /// 首页地址。
    pub home: String,
    /// 站内搜索模板；`None` 表示只能打开首页。
    pub search: Option<String>,
}

impl Site {
    /// 按是否有输入选择站内搜索或首页。
    pub fn url_for(&self, query: &str) -> String {
        let query = query.trim();
        match self.search.as_deref() {
            Some(template) if !query.is_empty() => render_template(template, query),
            _ => self.home.clone(),
        }
    }
}

/// 徽标中性底色（自定义项与未知引擎）。
const NEUTRAL_COLOR: &str = "#6B7280";

/// 内置搜索引擎：id、名称、模板、徽标底色。
const BUILTIN_ENGINES: [(&str, &str, &str, &str, &[&str]); 5] = [
    (
        "google",
        "Google",
        "https://www.google.com/search?q={query}",
        "#4285F4",
        &["谷歌", "goo"],
    ),
    (
        "bing",
        "必应",
        "https://www.bing.com/search?q={query}",
        "#00809D",
        &["必应"],
    ),
    (
        "duckduckgo",
        "DuckDuckGo",
        "https://duckduckgo.com/?q={query}",
        "#DE5833",
        &["duck", "ddg"],
    ),
    (
        "github",
        "GitHub",
        "https://github.com/search?q={query}&type=repositories",
        "#24292F",
        &["gh"],
    ),
    (
        "zhihu",
        "知乎",
        "https://www.zhihu.com/search?type=content&q={query}",
        "#0066FF",
        &["知乎", "zh"],
    ),
];

/// 内置网站：id、名称、首页、站内搜索模板（`None` 表示只能打开首页）。
const BUILTIN_SITES: [(&str, &str, &str, Option<&str>); 5] = [
    (
        "zhihu",
        "知乎",
        "https://www.zhihu.com/",
        Some("https://www.zhihu.com/search?type=content&q={query}"),
    ),
    ("cnki", "知网", "https://www.cnki.net/", None),
    ("dxy", "丁香园", "https://www.dxy.cn/", None),
    (
        "bilibili",
        "bilibili",
        "https://www.bilibili.com/",
        Some("https://search.bilibili.com/all?keyword={query}"),
    ),
    ("processon", "ProcessOn", "https://www.processon.com/", None),
];

/// 全部内置引擎。
pub fn builtin_engines() -> Vec<Engine> {
    BUILTIN_ENGINES
        .iter()
        .map(|(id, title, template, color, keywords)| Engine {
            id: (*id).to_string(),
            title: (*title).to_string(),
            template: (*template).to_string(),
            color: Some(color),
            keywords: keywords.iter().map(|k| (*k).to_string()).collect(),
        })
        .collect()
}

/// 全部内置网站。
pub fn builtin_sites() -> Vec<Site> {
    BUILTIN_SITES
        .iter()
        .map(|(id, title, home, search)| Site {
            id: (*id).to_string(),
            title: (*title).to_string(),
            home: (*home).to_string(),
            search: search.map(str::to_string),
        })
        .collect()
}

/// 生效的引擎列表：内置项套用设置覆盖，再追加自定义项。
pub fn engines(settings: &ConfigSnapshot) -> Vec<Engine> {
    let mut engines = builtin_engines();
    for engine in &mut engines {
        if let Some(value) = settings.str(&format!("{ENGINE_KEY_PREFIX}{}", engine.id)) {
            if !value.trim().is_empty() {
                engine.template = value.trim().to_string();
            }
        }
    }
    engines.extend(custom_engines(settings));
    engines
}

/// 生效的网站列表：内置项套用设置覆盖，再追加自定义项。
pub fn sites(settings: &ConfigSnapshot) -> Vec<Site> {
    let mut sites = builtin_sites();
    for site in &mut sites {
        if let Some(value) = settings.str(&format!("{SITE_KEY_PREFIX}{}", site.id)) {
            if !value.trim().is_empty() {
                site.home = value.trim().to_string();
            }
        }
    }
    sites.extend(custom_sites(settings));
    sites
}

/// 按 id 查引擎（含自定义项）。
pub fn find_engine(settings: &ConfigSnapshot, id: &str) -> Option<Engine> {
    engines(settings).into_iter().find(|engine| engine.id == id)
}

/// 按 id 查网站（含自定义项）。
pub fn find_site(settings: &ConfigSnapshot, id: &str) -> Option<Site> {
    sites(settings).into_iter().find(|site| site.id == id)
}

/// 有输入时是否仍列出全部引擎；默认开启。
pub fn engines_pinned(settings: &ConfigSnapshot) -> bool {
    settings.bool(ENGINES_PINNED_KEY).unwrap_or(true)
}

/// 把模板里的 `{query}` 换成百分号编码后的查询词。
///
/// 模板不含占位符时原样返回，等同「固定地址」。
pub fn render_template(template: &str, query: &str) -> String {
    if !template.contains(QUERY_PLACEHOLDER) {
        return template.to_string();
    }
    template.replace(QUERY_PLACEHOLDER, &encode_query(query))
}

/// 最小百分号编码：只放行 RFC 3986 unreserved 字符，空格编码成 `%20`。
pub fn encode_query(query: &str) -> String {
    let mut encoded = String::with_capacity(query.len());
    for byte in query.trim().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// 放大镜徽标：圆角方块 + 白色圆环与手柄。
///
/// 只用 `<rect>`/`<circle>`/`<line>`，不依赖字体与外部资源——SVG 渲染器
/// 对 `<text>` 的字形支持取决于系统字体，内置图标不该赌这个。
fn badge_svg(color: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
<rect x=\"0\" y=\"0\" width=\"24\" height=\"24\" rx=\"6\" fill=\"{color}\"/>\
<circle cx=\"11\" cy=\"10.5\" r=\"4.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\"/>\
<line x1=\"14.6\" y1=\"14.1\" x2=\"18.4\" y2=\"17.9\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
</svg>"
    )
}

/// 自定义引擎：`[{"title": "…", "template": "…"}]`。
fn custom_engines(settings: &ConfigSnapshot) -> Vec<Engine> {
    json_items(settings, CUSTOM_ENGINES_KEY)
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let title = item.get("title")?.as_str()?.trim().to_string();
            let template = item.get("template")?.as_str()?.trim().to_string();
            if title.is_empty() || template.is_empty() {
                return None;
            }
            let keywords = item
                .get("keywords")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect::<Vec<_>>()
                })
                .and_then(|raw| flick_domain::normalize_keywords(&raw).ok())
                .unwrap_or_default();
            Some(Engine {
                id: format!("custom-{index}"),
                title,
                template,
                color: None,
                keywords,
            })
        })
        .collect()
}

/// 自定义网站：`[{"title": "…", "url": "…", "search": "…"}]`，`search` 可省略。
fn custom_sites(settings: &ConfigSnapshot) -> Vec<Site> {
    json_items(settings, CUSTOM_SITES_KEY)
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let title = item.get("title")?.as_str()?.trim().to_string();
            let home = item.get("url")?.as_str()?.trim().to_string();
            if title.is_empty() || home.is_empty() {
                return None;
            }
            let search = item
                .get("search")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            Some(Site {
                id: format!("custom-{index}"),
                title,
                home,
                search,
            })
        })
        .collect()
}

/// 读一个 JSON 数组设置；类型不是数组时按空列表处理。
fn json_items(settings: &ConfigSnapshot, key: &str) -> Vec<serde_json::Value> {
    match settings.value(key) {
        Some(SettingValue::Json(serde_json::Value::Array(items))) => items.clone(),
        _ => Vec::new(),
    }
}

/// 插件设置声明：内置项逐个可改，外加两组自定义列表与常驻开关。
pub fn settings_declarations() -> Vec<SettingDecl> {
    let mut declarations = Vec::new();
    for (id, title, template, _, _keywords) in BUILTIN_ENGINES {
        declarations.push(string_decl(
            format!("{ENGINE_KEY_PREFIX}{id}"),
            format!("{title} 搜索模板"),
            "用 {query} 代表查询词；留空恢复默认。".to_string(),
            template.to_string(),
        ));
    }
    for (id, title, home, _) in BUILTIN_SITES {
        declarations.push(string_decl(
            format!("{SITE_KEY_PREFIX}{id}"),
            format!("{title} 网址"),
            "点击该网站时打开的地址；留空恢复默认。".to_string(),
            home.to_string(),
        ));
    }
    declarations.push(SettingDecl {
        key: ENGINES_PINNED_KEY.to_string(),
        renamed_from: None,
        label: "固定搜索引擎".to_string(),
        description: "输入文字后仍列出全部引擎，点一下即用当前文字搜索。".to_string(),
        kind: SettingKind::Bool,
        default: Some(SettingValue::Bool(true)),
        secret: false,
        unit: None,
    });
    declarations.push(SettingDecl {
        key: CUSTOM_ENGINES_KEY.to_string(),
        renamed_from: None,
        label: "自定义搜索引擎".to_string(),
        description:
            "JSON 数组，元素形如 {\"title\":\"名称\",\"template\":\"https://…?q={query}\"}。"
                .to_string(),
        kind: SettingKind::Json,
        default: Some(SettingValue::Json(serde_json::Value::Array(Vec::new()))),
        secret: false,
        unit: None,
    });
    declarations.push(SettingDecl {
        key: CUSTOM_SITES_KEY.to_string(),
        renamed_from: None,
        label: "自定义网站".to_string(),
        description: "JSON 数组，元素形如 {\"title\":\"名称\",\"url\":\"https://…\"}，可选 \"search\" 站内搜索模板。"
            .to_string(),
        kind: SettingKind::Json,
        default: Some(SettingValue::Json(serde_json::Value::Array(Vec::new()))),
        secret: false,
        unit: None,
    });
    declarations
}

/// 构造一条字符串设置声明。
fn string_decl(key: String, label: String, description: String, default: String) -> SettingDecl {
    SettingDecl {
        key,
        renamed_from: None,
        label,
        description,
        kind: SettingKind::String,
        default: Some(SettingValue::String(default)),
        secret: false,
        unit: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(values: &[(&str, SettingValue)]) -> ConfigSnapshot {
        ConfigSnapshot {
            namespace: "flick.builtin.web_favorite".to_string(),
            revision: 1,
            values: values
                .iter()
                .map(|(key, value)| ((*key).to_string(), value.clone()))
                .collect(),
        }
    }

    #[test]
    fn builtin_engines_have_managed_keywords() {
        let google = builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置");
        assert!(google.keywords.iter().any(|k| k == "谷歌"));
        assert!(google.keywords.iter().any(|k| k == "goo"));
        for e in builtin_engines() {
            assert!(
                !e.keywords.is_empty() && e.keywords.len() <= 3,
                "engine {} keywords {:?}",
                e.id,
                e.keywords
            );
        }
    }

    #[test]
    fn encodes_spaces_and_keeps_unreserved() {
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("Rust 语言"), "Rust%20%E8%AF%AD%E8%A8%80");
        assert_eq!(encode_query("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn renders_query_placeholder() {
        assert_eq!(
            render_template("https://x/?q={query}", "a b"),
            "https://x/?q=a%20b"
        );
        // 无占位符：按固定地址处理。
        assert_eq!(render_template("https://x/", "a"), "https://x/");
    }

    #[test]
    fn settings_override_engine_template_and_site_home() {
        let settings = snapshot(&[
            (
                "engine_google",
                SettingValue::String("https://g.example/?q={query}".into()),
            ),
            (
                "site_zhihu",
                SettingValue::String("https://z.example/".into()),
            ),
        ]);
        let google = find_engine(&settings, "google").expect("Google 存在");
        assert_eq!(google.url_for("rust"), "https://g.example/?q=rust");
        let zhihu = find_site(&settings, "zhihu").expect("知乎存在");
        assert_eq!(zhihu.url_for(""), "https://z.example/");
        // 未被覆盖的引擎保持内置模板。
        let bing = find_engine(&settings, "bing").expect("必应存在");
        assert_eq!(bing.url_for("rust"), "https://www.bing.com/search?q=rust");
    }

    #[test]
    fn blank_override_falls_back_to_builtin() {
        let settings = snapshot(&[("engine_bing", SettingValue::String("   ".into()))]);
        let bing = find_engine(&settings, "bing").expect("必应存在");
        assert_eq!(bing.url_for("x"), "https://www.bing.com/search?q=x");
    }

    #[test]
    fn custom_lists_append_after_builtins() {
        let settings = snapshot(&[
            (
                "custom_engines",
                SettingValue::Json(serde_json::json!([
                    {"title": "Mwmbl", "template": "https://mwmbl.org/?q={query}"},
                    {"title": "", "template": "https://ignored.example/"}
                ])),
            ),
            (
                "custom_sites",
                SettingValue::Json(serde_json::json!([
                    {"title": "示例站", "url": "https://example.com/", "search": "https://example.com/s?q={query}"}
                ])),
            ),
        ]);
        let engines = engines(&settings);
        assert_eq!(engines.len(), 6);
        assert_eq!(engines[5].id, "custom-0");
        let custom = find_engine(&settings, "custom-0").expect("自定义引擎可查");
        assert_eq!(custom.url_for("rust"), "https://mwmbl.org/?q=rust");
        let sites = sites(&settings);
        assert_eq!(sites.len(), 6);
        let custom_site = find_site(&settings, "custom-0").expect("自定义网站可查");
        assert_eq!(custom_site.url_for("a b"), "https://example.com/s?q=a%20b");
        assert_eq!(custom_site.url_for(""), "https://example.com/");
    }

    #[test]
    fn sites_without_search_template_only_open_home() {
        let settings = snapshot(&[]);
        let cnki = find_site(&settings, "cnki").expect("知网存在");
        assert_eq!(cnki.url_for("论文"), "https://www.cnki.net/");
    }

    #[test]
    fn declaration_keys_stay_within_plugin_key_rules() {
        for declaration in settings_declarations() {
            assert!(
                !declaration.key.contains('.'),
                "插件设置短 key 不得含 '.'：{}",
                declaration.key
            );
            declaration.validate().expect("声明自身合法");
        }
    }
}
