//! 模板 SVG 图标生成器。
//!
//! 三套模板：引擎（彩色圆形放大镜徽标）、站点（彩色圆角方块 + 链接/地球
//! 图案）、分类（靛蓝圆角方块 + 标签图案）。「网页收藏」action 与插件
//! manifest 的图标复用站点模板。
//!
//! 只用 `<rect>`/`<circle>`/`<path>`，不依赖 `<text>` 与外部资源——SVG
//! 渲染器对字形的支持取决于系统字体，内置图标不该赌这个。

/// 模板中性底色（自定义项）。
pub const NEUTRAL_COLOR: &str = "#6B7280";

/// 引擎徽标底色表：按内置 id 给品牌色，未知引擎用中性色。
pub fn engine_color(id: &str) -> &'static str {
    match id {
        "google" => "#4285F4",
        "bing" => "#00809D",
        "duckduckgo" => "#DE5833",
        "github" => "#24292F",
        "zhihu" => "#0066FF",
        _ => NEUTRAL_COLOR,
    }
}

/// 引擎模板：彩色圆形 + 白色放大镜。
pub fn engine_svg(color: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
<circle cx=\"12\" cy=\"12\" r=\"12\" fill=\"{color}\"/>\
<circle cx=\"11\" cy=\"10.5\" r=\"4.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\"/>\
<line x1=\"14.6\" y1=\"14.1\" x2=\"18.4\" y2=\"17.9\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
</svg>"
    )
}

/// 站点模板：圆角方块 + 白色「链环」图案。
///
/// 「网页收藏」action 与插件 manifest 也用这一枚。
pub fn site_svg(color: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
<rect x=\"0\" y=\"0\" width=\"24\" height=\"24\" rx=\"6\" fill=\"{color}\"/>\
<path d=\"M10.2 13.8 13.8 10.2\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
<path d=\"M8.9 11.5 7.3 13.1a2.9 2.9 0 0 0 4.1 4.1l1.6-1.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
<path d=\"M15.1 12.5 16.7 10.9a2.9 2.9 0 0 0-4.1-4.1l-1.6 1.6\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linecap=\"round\"/>\
</svg>"
    )
}

/// 分类模板：靛蓝圆角方块 + 白色「标签」图案（带穿孔）。
pub fn category_svg(color: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
<rect x=\"0\" y=\"0\" width=\"24\" height=\"24\" rx=\"6\" fill=\"{color}\"/>\
<path d=\"M12.2 4.6 19.4 11.8a1.8 1.8 0 0 1 0 2.55l-5.05 5.05a1.8 1.8 0 0 1-2.55 0L4.6 12.2V6.4a1.8 1.8 0 0 1 1.8-1.8Z\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2\" stroke-linejoin=\"round\"/>\
<circle cx=\"9\" cy=\"9\" r=\"1.5\" fill=\"#FFFFFF\"/>\
</svg>"
    )
}

/// 站点/插件/「网页收藏」action 共用的品牌色。
pub const SITE_BRAND_COLOR: &str = "#4F46E5";
/// 分类模板的品牌色。
pub const CATEGORY_BRAND_COLOR: &str = "#7C3AED";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_contain_no_text_elements() {
        for svg in [engine_svg("#111"), site_svg("#222"), category_svg("#333")] {
            assert!(!svg.contains("<text"), "模板不得依赖 <text> 字形");
            assert!(svg.starts_with("<svg"));
            assert!(svg.ends_with("</svg>"));
        }
    }

    #[test]
    fn engine_color_known_and_fallback() {
        assert_eq!(engine_color("google"), "#4285F4");
        assert_eq!(engine_color("custom-x"), NEUTRAL_COLOR);
    }
}
