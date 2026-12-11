//! 面板 Surface 相关的纯函数：插件身份与图标字节读取。

use flick_application::presenter::PanelState;

/// 从 Surface 的 params 读取展示用标题与可选图标字符串。
pub fn surface_display(panel: &PanelState) -> Option<(String, Option<String>)> {
    let params = &panel.opened_surface()?.params;
    let title = params.get(flick_domain::SURFACE_TITLE_PARAM)?.clone();
    let icon = params.get(flick_domain::PLUGIN_ICON_PARAM).cloned();
    Some((title, icon))
}

/// 判断一段字节是否是可交给 SVGRenderer 的 UTF-8 SVG 文本。
///
/// 图标渲染路径只支持 SVG；应用/插件图标也可能指向 PNG 等二进制文件，
/// 若直接传给 GPUI 的 SVG 渲染器会反复打印
/// `provided data has not an UTF-8 encoding`。这里提前过滤掉非 SVG 字节。
pub(crate) use flick_plugin_ui_gpui::plugin_icon_bytes;

