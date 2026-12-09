//! URL 模板渲染与图标解析。
//!
//! 重构后插件不再向 flick 注册 settings（数据自管，见 [`super::store`]），
//! 本模块只保留两件与数据形态无关的纯函数：
//!
//! - [`render_template`] / [`encode_query`]：把 `{query}` 换成百分号编码的
//!   查询词；
//! - [`engine_icon`] / [`site_icon`] / [`category_icon`]：把条目的
//!   [`Icon`](super::model::Icon) 解析成渲染层可用的
//!   [`IconRef`](flick_domain::IconRef)（模板 SVG 内联 / 自定义文件路径）。

use std::path::Path;

use flick_domain::IconRef;

use super::model::{Category, Engine, Icon, Site};

/// 模板里代表查询词占位符。
const QUERY_PLACEHOLDER: &str = "{query}";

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

/// 引擎条目的图标。
pub fn engine_icon(engine: &Engine, icons_dir: Option<&Path>) -> IconRef {
    resolve_icon(&engine.icon, icons_dir, || {
        super::icons::engine_svg(super::icons::engine_color(&engine.id))
    })
}

/// 站点条目的图标。
pub fn site_icon(site: &Site, icons_dir: Option<&Path>) -> IconRef {
    resolve_icon(&site.icon, icons_dir, || {
        super::icons::site_svg(super::icons::SITE_BRAND_COLOR)
    })
}

/// 分类条目的图标。
pub fn category_icon(category: &Category, icons_dir: Option<&Path>) -> IconRef {
    resolve_icon(&category.icon, icons_dir, || {
        super::icons::category_svg(super::icons::CATEGORY_BRAND_COLOR)
    })
}

/// 图标解析的共享逻辑：模板走内联 SVG，自定义走文件路径。
///
/// `icons_dir` 为 `None`（无宿主）或文件缺失时回退模板——图标缺失不该让
/// 整行结果消失。
pub fn resolve_icon(
    icon: &Icon,
    icons_dir: Option<&Path>,
    template: impl FnOnce() -> String,
) -> IconRef {
    match icon {
        Icon::Template => IconRef::Svg(template()),
        Icon::Custom { file } => {
            let path = icons_dir.map(|dir| super::icon_store::icon_path(dir, file));
            match path {
                Some(path) if path.exists() => IconRef::Path(path.display().to_string()),
                _ => IconRef::Svg(template()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_favorite::model::builtin_engines;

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
    fn template_icons_render_inline_svg() {
        let google = builtin_engines()
            .into_iter()
            .find(|e| e.id == "google")
            .expect("google 内置");
        let icon = engine_icon(&google, None);
        let IconRef::Svg(svg) = icon else {
            panic!("模板图标应是内联 SVG");
        };
        assert!(svg.contains("#4285F4"));
    }

    #[test]
    fn missing_custom_icon_falls_back_to_template() {
        let mut engine = builtin_engines().remove(0);
        engine.icon = Icon::Custom {
            file: "missing.svg".into(),
        };
        let icon = engine_icon(&engine, None);
        assert!(matches!(icon, IconRef::Svg(_)));
    }
}
