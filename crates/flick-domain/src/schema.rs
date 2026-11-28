//! 插件可声明的输入 schema 与图标引用。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 图标引用：插件可以内联 SVG，也可以给出图片路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconRef {
    /// 内联 SVG 文本（推荐，随插件包分发、无外部依赖）。
    Svg(String),
    /// 相对于插件资源目录或可执行文件的图片路径。
    Path(String),
}

/// 一个输入字段的类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputFieldKind {
    /// 单行文本。
    Text {
        /// 输入框占位符。
        placeholder: Option<String>,
        /// 预填值。
        default: Option<String>,
    },
    /// 布尔开关。
    Bool {
        /// 默认是否开启。
        default: bool,
    },
    /// 枚举选择。
    Enum {
        /// 可选项。
        options: Vec<String>,
        /// 默认选项。
        default: Option<String>,
    },
}

/// 一个输入字段声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputField {
    /// 字段名（参数键）。
    pub name: String,
    /// 展示给用户的标题。
    pub title: String,
    /// 是否必填。
    pub required: bool,
    /// 字段类型。
    pub kind: InputFieldKind,
}

/// Action / Search Provider 的输入参数声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InputSchema {
    /// 字段列表，顺序即展示顺序。
    pub fields: Vec<InputField>,
}

impl InputSchema {
    /// 空 schema：不需要任何参数。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 只有「恰好一个必填文本字段」的 schema 可以让面板直接进入搜索模式。
    pub fn single_required_text_field(&self) -> Option<&InputField> {
        if self.fields.len() != 1 {
            return None;
        }
        let field = &self.fields[0];
        (field.required && matches!(field.kind, InputFieldKind::Text { .. })).then_some(field)
    }

    /// 返回第一个缺失的必填字段。
    pub fn first_missing<'a>(
        &'a self,
        values: &BTreeMap<String, String>,
    ) -> Option<&'a InputField> {
        self.fields
            .iter()
            .find(|field| field.required && !values.contains_key(&field.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_field(name: &str, required: bool) -> InputField {
        InputField {
            name: name.to_string(),
            title: name.to_string(),
            required,
            kind: InputFieldKind::Text {
                placeholder: Some("输入…".to_string()),
                default: None,
            },
        }
    }

    #[test]
    fn icon_ref_roundtrips_through_json() {
        let icon = IconRef::Svg("<svg/>".to_string());
        let json = serde_json::to_string(&icon).expect("序列化");
        let back: IconRef = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, icon);
    }

    #[test]
    fn single_required_text_field_is_detected() {
        let schema = InputSchema {
            fields: vec![text_field("query", true)],
        };
        assert_eq!(
            schema.single_required_text_field().map(|f| f.name.as_str()),
            Some("query")
        );
    }

    #[test]
    fn single_optional_text_field_is_not_search_mode() {
        let schema = InputSchema {
            fields: vec![text_field("query", false)],
        };
        assert!(schema.single_required_text_field().is_none());
    }

    #[test]
    fn multiple_fields_are_not_search_mode() {
        let schema = InputSchema {
            fields: vec![text_field("a", true), text_field("b", true)],
        };
        assert!(schema.single_required_text_field().is_none());
    }

    #[test]
    fn first_missing_reports_required_field_only() {
        let schema = InputSchema {
            fields: vec![text_field("query", true), text_field("lang", false)],
        };
        let values = BTreeMap::new();
        assert_eq!(
            schema.first_missing(&values).map(|f| f.name.as_str()),
            Some("query")
        );

        let mut filled = BTreeMap::new();
        filled.insert("query".to_string(), "rust".to_string());
        assert!(schema.first_missing(&filled).is_none());
    }
}
