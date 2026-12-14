//! gpui 侧的窗口控制图标：把 SVG 包成可以直接 `img()` 的图片资源。
//!
//! 图标集与风格推断在 [`flick_plugin_ui::window_controls`]；这里只留下
//! 「SVG 字节 → `Arc<Image>`」这一步。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui_kit::{Image, ImageFormat};

pub use flick_plugin_ui::window_controls::{
    WindowControlIconSet, WindowControlKind, detect_auto_style, detect_auto_style_from_env,
    icon_set,
};

/// 把图标字节包装成 GPUI 图片资源。
///
/// 不能使用 `Icon::data()`：该路径会把 SVG 当作 alpha mask 再用主题色
/// 整体染色，导致原 SVG 的多色与重叠图形丢失。`img()` 走
/// `render_single_frame`，会保留 SVG 自身颜色。
pub fn icon_image(set: &WindowControlIconSet, kind: WindowControlKind, hovered: bool) -> Arc<Image> {
    let bytes = set.icon(kind, hovered);
    Arc::new(Image {
        format: ImageFormat::Svg,
        bytes: bytes.to_vec(),
        id: image_id(bytes),
    })
}

/// 为编译期固定的 SVG 字节生成稳定缓存 id。
fn image_id(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::WindowControlStyle;

    #[test]
    fn custom_icons_are_svg_images_with_stable_ids() {
        let set = icon_set(WindowControlStyle::Adwaita, flick_plugin_ui::theme::ThemeMode::Dark)
            .unwrap();
        let image = icon_image(set, WindowControlKind::Close, false);
        assert_eq!(image.format, ImageFormat::Svg);
        assert!(!image.bytes.is_empty());
        assert_eq!(
            image.id,
            icon_image(set, WindowControlKind::Close, false).id
        );
    }
}
