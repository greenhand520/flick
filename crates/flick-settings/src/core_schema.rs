//! 宿主（`core`）命名空间的默认设置 schema。

use flick_domain::settings::{
    SettingDecl, SettingKind, SettingNamespace, SettingSchema, SettingValue,
};

/// `core` schema 当前版本。v2 增加快捷键、最近使用、自动粘贴、自动清空；
/// v3 将 `shortcut.show_search` 改名为 `shortcut.toggle_search`（保留值迁移）；
/// v4 增加 `theme.window_controls`（独立窗口控制按钮风格）；
/// v5 增加 `theme.name`（主题包选择）。
pub const CORE_SCHEMA_VERSION: u32 = 5;

/// 构造宿主默认 schema（只带内置 gnome）。
pub fn core_schema() -> SettingSchema {
    core_schema_with_themes(&[flick_domain::theme::ThemeOption {
        id: "gnome".to_string(),
        name: "GNOME".to_string(),
    }])
}

/// 构造宿主默认 schema，`theme.name` 的 variants 来自当前可用主题。
pub fn core_schema_with_themes(themes: &[flick_domain::theme::ThemeOption]) -> SettingSchema {
    let mut theme_ids: Vec<String> = themes.iter().map(|theme| theme.id.clone()).collect();
    if theme_ids.is_empty() {
        theme_ids.push("gnome".to_string());
    }
    SettingSchema {
        namespace: SettingNamespace::Core,
        declarations: vec![
            SettingDecl {
                key: "theme.mode".to_string(),
                renamed_from: None,
                label: "主题模式".to_string(),
                description: "界面明暗主题；dark 为深色，light 为浅色。".to_string(),
                kind: SettingKind::Enum {
                    variants: vec!["dark".to_string(), "light".to_string()],
                },
                default: Some(SettingValue::Enum("dark".to_string())),
                secret: false,
                unit: None,
            },
            SettingDecl {
                key: "theme.name".to_string(),
                renamed_from: None,
                label: "主题".to_string(),
                description: "gnome 为代码内置默认主题；其余可选主题从 ~/.config/flick/theme 读取。".to_string(),
                kind: SettingKind::Enum { variants: theme_ids },
                default: Some(SettingValue::Enum("gnome".to_string())),
                secret: false,
                unit: None,
            },
            SettingDecl {
                key: "theme.window_controls".to_string(),
                renamed_from: None,
                label: "窗口控制按钮风格".to_string(),
                description: "独立窗口右上角最小化、最大化、关闭按钮的图标风格；auto 按当前桌面环境自动选择。"
                    .to_string(),
                kind: SettingKind::Enum {
                    variants: flick_domain::WindowControlStyle::setting_variants(),
                },
                default: Some(SettingValue::Enum("auto".to_string())),
                secret: false,
                unit: None,
            },
            SettingDecl {
                key: "search.result_limit".to_string(),
                renamed_from: None,
                label: "搜索结果上限".to_string(),
                description: "单次展示的结果条数上限。".to_string(),
                kind: SettingKind::Integer {
                    min: 8,
                    max: 40,
                    step: Some(8),
                },
                default: Some(SettingValue::Integer(16)),
                secret: false,
                unit: Some("条".to_string()),
            },
            SettingDecl {
                key: "shortcut.toggle_search".to_string(),
                renamed_from: Some("shortcut.show_search".to_string()),
                label: "切换面板快捷键".to_string(),
                description: "切换搜索面板可见性的全局快捷键。".to_string(),
                kind: SettingKind::Accelerator,
                default: Some(SettingValue::Accelerator("Alt+Space".to_string())),
                secret: false,
                unit: None,
            },
            SettingDecl {
                key: "search.show_recent".to_string(),
                renamed_from: None,
                label: "显示最近使用".to_string(),
                description: "搜索面板顶部显示最近使用过的动作。".to_string(),
                kind: SettingKind::Bool,
                default: Some(SettingValue::Bool(true)),
                secret: false,
                unit: None,
            },
            SettingDecl {
                key: "search.autopaste_secs".to_string(),
                renamed_from: None,
                label: "自动粘贴剪贴板".to_string(),
                description: "唤出面板时自动带入最近复制的文本或图片；0 表示关闭。".to_string(),
                kind: SettingKind::Integer {
                    min: 0,
                    max: 30,
                    step: Some(2),
                },
                default: Some(SettingValue::Integer(6)),
                secret: false,
                unit: Some("秒".to_string()),
            },
            SettingDecl {
                key: "search.autoclear_minutes".to_string(),
                renamed_from: None,
                label: "自动清空输入".to_string(),
                description: "面板隐藏超过该时长后，下次唤出清空上次的输入与结果；0 表示永不自动清空。"
                    .to_string(),
                kind: SettingKind::Integer {
                    min: 0,
                    max: 10,
                    step: Some(1),
                },
                default: Some(SettingValue::Integer(1)),
                secret: false,
                unit: Some("分钟".to_string()),
            },
        ],
        schema_version: CORE_SCHEMA_VERSION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_schema_declares_eight_keys() {
        let schema = core_schema();
        let keys: Vec<&str> = schema
            .declarations
            .iter()
            .map(|decl| decl.key.as_str())
            .collect();
        assert_eq!(
            keys,
            vec![
                "theme.mode",
                "theme.name",
                "theme.window_controls",
                "search.result_limit",
                "shortcut.toggle_search",
                "search.show_recent",
                "search.autopaste_secs",
                "search.autoclear_minutes",
            ]
        );
        assert_eq!(schema.schema_version, 5);
        let shortcut = schema
            .declarations
            .iter()
            .find(|decl| decl.key == "shortcut.toggle_search")
            .expect("toggle_search declaration");
        assert_eq!(shortcut.renamed_from.as_deref(), Some("shortcut.show_search"));
    }


    #[test]
    fn core_schema_with_themes_uses_dynamic_variants() {
        let options = vec![
            flick_domain::theme::ThemeOption {
                id: "gnome".into(),
                name: "GNOME".into(),
            },
            flick_domain::theme::ThemeOption {
                id: "example".into(),
                name: "Example".into(),
            },
        ];
        let schema = core_schema_with_themes(&options);
        let decl = schema
            .declarations
            .iter()
            .find(|decl| decl.key == "theme.name")
            .unwrap();
        assert_eq!(
            decl.kind,
            SettingKind::Enum {
                variants: vec!["gnome".into(), "example".into()]
            }
        );
        assert_eq!(decl.default, Some(SettingValue::Enum("gnome".into())));
    }

    #[test]
    fn core_schema_defaults_pass_validation() {
        for decl in core_schema().declarations {
            let default = decl.default.as_ref().expect("default value");
            decl.kind
                .validate(default)
                .unwrap_or_else(|error| panic!("{}: {error}", decl.key));
        }
    }
}
