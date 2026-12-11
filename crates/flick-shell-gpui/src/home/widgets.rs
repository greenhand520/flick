//! 主页窗口专用控件与纯函数（搜索面板不共用）。
//!
//! 设置页与概览页的卡片、图例、设置值转换都只服务主页窗口，因此与
//! [`crate::panel::widgets`]（面板/Surface 共用控件）分开维护。
use gpui_kit::component::label::Label;
use gpui_kit::*;

use crate::theme::{self, CARD_RADIUS};
use flick_plugin_ui_gpui::col;

use super::parse_json_value;

/// 把设置项的输入文本转成领域值；类型不符或越界时返回 `None`。
///
/// `Bool`/`Enum` 不走文本输入，因此这里只处理其余四种。
pub(crate) fn setting_value_from_text(
    kind: &flick_domain::SettingKind,
    text: &str,
) -> Option<flick_domain::SettingValue> {
    use flick_domain::{SettingKind, SettingValue};
    match kind {
        SettingKind::Integer { min, max, step } => {
            let number = text.trim().parse::<i64>().ok()?;
            if !(*min..=*max).contains(&number) {
                return None;
            }
            if let Some(step) = step {
                if *step <= 0 || (number - min) % step != 0 {
                    return None;
                }
            }
            Some(SettingValue::Integer(number))
        }
        SettingKind::String => Some(SettingValue::String(text.to_string())),
        SettingKind::Path => Some(SettingValue::Path(text.to_string())),
        SettingKind::Json => parse_json_value(text).map(SettingValue::Json),
        SettingKind::Accelerator => {
            // 主要入口是捕获框；这里兼容手工输入，规则与 `SettingKind::validate` 一致。
            let normalized = flick_domain::normalize_shortcut(text).ok()?;
            if normalized.split('+').count() < 2 {
                return None;
            }
            Some(SettingValue::Accelerator(normalized))
        }
        SettingKind::Bool | SettingKind::Enum { .. } => None,
    }
}

/// 主页通用卡片容器：统一 13px 圆角、卡片底色与边框。
pub(crate) fn home_card(ui: &theme::UiTheme) -> Div {
    div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .p(px(12.0))
}

/// 概览页统计卡片。
pub(crate) fn stat_card(label: &'static str, value: usize, ui: &theme::UiTheme) -> AnyElement {
    div()
        .flex_1()
        .h(px(64.0))
        .rounded(px(CARD_RADIUS))
        .bg(col(ui.surface))
        .border_1()
        .border_color(col(ui.border))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(
            Label::new(value.to_string())
                .text_size(px(18.0))
                .text_color(col(ui.text)),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 条形图图例项。
pub(crate) fn legend(
    color: impl Into<flick_domain::theme::ThemeColor>,
    label: &'static str,
    ui: &theme::UiTheme,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .rounded(px(2.0))
                .bg(col(color.into())),
        )
        .child(
            Label::new(label)
                .text_size(px(11.0))
                .text_color(col(ui.text_muted)),
        )
        .into_any_element()
}

/// 渲染文件/图片附件 chip；没有附件时返回 `None`（完全不占高度）。
/// 按步进求下一个值；越界返回 `None`（按钮置灰、不响应点击）。
pub(crate) fn stepped_value(
    current: i64,
    step: i64,
    min: i64,
    max: i64,
    delta: i64,
) -> Option<i64> {
    let next = current.saturating_add(step.saturating_mul(delta));
    (min..=max).contains(&next).then_some(next)
}

/// 把 gpui 的一次按键归一化成快捷键字符串；缺修饰键或归一化失败返回 `None`。
///
/// `Keystroke` 自带的 `Display` 是 `ctrl-alt-space` 这种小写连字符格式，
/// 不能直接喂给 `normalize_shortcut`——必须自己拼 `Ctrl+Alt+Space`。
#[allow(dead_code)] // 目前仅单测覆盖：主页加速键采集尚未接线。
pub(crate) fn accelerator_from_keystroke(keystroke: &gpui::Keystroke) -> Option<String> {
    let modifiers = &keystroke.modifiers;
    // `Fn` 不在 `normalize_shortcut` 的修饰键表里，直接拒绝。
    if modifiers.function {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push("Super");
    }
    // 至少一个修饰键，否则单键会抢走全局输入。
    if parts.is_empty() {
        return None;
    }
    parts.push(keystroke.key.as_str());
    flick_domain::normalize_shortcut(&parts.join("+")).ok()
}

/// 设置页枚举值的展示文案：底层仍保留 `gpui` 兼容旧配置，界面显示 `default`。
pub(crate) fn setting_variant_label(variant: &str) -> &str {
    match variant {
        "gpui" => "default",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    // 显式导入而非 `use super::*`：glob 会把 gpui_kit 宏带进来，触发
    // `#[test]` 展开的递归上限。
    use super::{accelerator_from_keystroke, setting_value_from_text, setting_variant_label,
        stepped_value};
    use flick_domain::{SettingKind, SettingValue};
    // `gpui_kit` 把 gpui 自身重导出为 `gpui`，测试模块里要单独引入。
    use gpui_kit::gpui;

    #[test]
    fn integer_setting_rejects_out_of_range_and_garbage() {
        let kind = SettingKind::Integer {
            min: 1,
            max: 20,
            step: None,
        };
        assert_eq!(
            setting_value_from_text(&kind, "5"),
            Some(SettingValue::Integer(5))
        );
        assert_eq!(setting_value_from_text(&kind, "21"), None);
        assert_eq!(setting_value_from_text(&kind, "abc"), None);
    }

    #[test]
    fn stepped_value_stops_at_bounds() {
        assert_eq!(stepped_value(20, 5, 5, 30, 1), Some(25));
        assert_eq!(stepped_value(20, 5, 5, 30, -1), Some(15));
        assert_eq!(stepped_value(30, 5, 5, 30, 1), None);
        assert_eq!(stepped_value(5, 5, 5, 30, -1), None);
        // 0 是合法的「关闭」值，不能被当成下界排除。
        assert_eq!(stepped_value(2, 2, 0, 30, -1), Some(0));
    }

    #[test]
    fn accelerator_requires_modifier_key() {
        let plain = gpui::Keystroke {
            modifiers: gpui::Modifiers::default(),
            key: "a".to_string(),
            key_char: None,
        };
        assert_eq!(accelerator_from_keystroke(&plain), None);

        let with_alt = gpui::Keystroke {
            modifiers: gpui::Modifiers {
                alt: true,
                ..gpui::Modifiers::default()
            },
            key: "space".to_string(),
            key_char: None,
        };
        assert_eq!(
            accelerator_from_keystroke(&with_alt),
            Some("Alt+Space".to_string())
        );
    }

    #[test]
    fn accelerator_text_requires_modifier() {
        let kind = SettingKind::Accelerator;
        assert_eq!(
            setting_value_from_text(&kind, "alt+space"),
            Some(SettingValue::Accelerator("Alt+Space".to_string()))
        );
        assert_eq!(setting_value_from_text(&kind, "space"), None);
    }

    #[test]
    fn json_setting_requires_parseable_text() {
        let kind = SettingKind::Json;
        assert!(matches!(
            setting_value_from_text(&kind, "{\"a\":1}"),
            Some(SettingValue::Json(_))
        ));
        assert_eq!(setting_value_from_text(&kind, "oops"), None);
    }

    #[test]
    fn text_channel_ignores_bool_and_enum() {
        assert_eq!(setting_value_from_text(&SettingKind::Bool, "true"), None);
        assert_eq!(
            setting_value_from_text(
                &SettingKind::Enum {
                    variants: vec!["dark".to_string()]
                },
                "dark"
            ),
            None
        );
    }

    #[test]
    fn setting_variant_label_displays_default_for_gpui() {
        assert_eq!(setting_variant_label("gpui"), "default");
        assert_eq!(setting_variant_label("adwaita"), "adwaita");
    }
}
