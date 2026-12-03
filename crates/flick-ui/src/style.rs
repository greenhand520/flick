//! Surface 样式（纯数据，不依赖 gpui）与高度估算。

use flick_domain::{ButtonTone, SpacerSize, SurfaceContent, SurfaceNode};

/// 一套 Surface 呈现样式（颜色 + 尺寸）。默认值仅为高度估算服务时使用。
#[derive(Debug, Clone, Copy)]
pub struct SurfaceStyle {
    /// 面板底色（Surface 根容器的背景，通常近不透明）。
    pub panel_bg: (u8, u8, u8, u8),
    /// 卡片/输入框等次级表面背景（半透明叠加在 `panel_bg` 之上）。
    pub surface: (u8, u8, u8, u8),
    /// 正文文字颜色。
    pub text: (u8, u8, u8, u8),
    /// 次要文字颜色（说明、占位、计数等弱化信息）。
    pub text_muted: (u8, u8, u8, u8),
    /// 描边/分隔线颜色。
    pub border: (u8, u8, u8, u8),
    /// 中性徽标颜色（无明确语义的标签）。
    pub badge_neutral: (u8, u8, u8, u8),
    /// 信息类徽标颜色（提示、说明）。
    pub badge_info: (u8, u8, u8, u8),
    /// 成功类徽标颜色（完成、可用）。
    pub badge_success: (u8, u8, u8, u8),
    /// 警告类徽标颜色（需注意但未失败）。
    pub badge_warning: (u8, u8, u8, u8),
    /// 危险类徽标颜色（错误、失败、破坏性操作）。
    pub badge_danger: (u8, u8, u8, u8),
    /// 主按钮背景（通常取主题 primary/selected 背景）。
    pub primary: (u8, u8, u8, u8),
    /// 主按钮前景（通常取主题 selected 前景）。
    pub primary_fg: (u8, u8, u8, u8),
    /// 主题强调色。
    pub accent: (u8, u8, u8, u8),
    /// 强调色文字。
    pub accent_fg: (u8, u8, u8, u8),
    /// 危险色。
    pub danger: (u8, u8, u8, u8),
    /// 成功色。
    pub success: (u8, u8, u8, u8),
    /// 警告色。
    pub warning: (u8, u8, u8, u8),
    /// 行圆角半径（卡片、按钮、行背景共用）。
    pub radius_row: f32,
    /// 卡片圆角。
    pub radius_card: f32,
    /// 按钮圆角。
    pub radius_button: f32,
    /// 输入框圆角。
    pub radius_input: f32,
    /// 结果矩形圆角。
    pub radius_result: f32,
    /// 块内水平内边距（卡片、代码块左右留白）。
    pub pad: f32,
    /// 行间距（同一分组内相邻行之间的垂直间隔）。
    pub row_gap: f32,
    /// 单行文字高度（代码块按行数估算高度时使用）。
    pub line_height: f32,
    /// 分组间距（不同 section 之间的垂直间隔）。
    pub section_gap: f32,
}

impl Default for SurfaceStyle {
    fn default() -> Self {
        Self {
            panel_bg: (20, 20, 24, 250),
            surface: (255, 255, 255, 10),
            text: (230, 225, 229, 255),
            text_muted: (154, 154, 160, 255),
            border: (255, 255, 255, 26),
            badge_neutral: (154, 154, 160, 255),
            badge_info: (120, 180, 255, 255),
            badge_success: (120, 200, 140, 255),
            badge_warning: (240, 190, 90, 255),
            badge_danger: (240, 120, 120, 255),
            primary: (103, 80, 164, 255),
            primary_fg: (255, 255, 255, 255),
            accent: (76, 141, 255, 255),
            accent_fg: (255, 255, 255, 255),
            danger: (230, 45, 66, 255),
            success: (52, 199, 123, 255),
            warning: (245, 181, 68, 255),
            radius_row: 13.0,
            radius_card: 13.0,
            radius_button: 10.0,
            radius_input: 13.0,
            radius_result: 13.0,
            pad: 10.0,
            row_gap: 8.0,
            line_height: 22.0,
            section_gap: 10.0,
        }
    }
}

impl SurfaceStyle {
    /// 从宿主主题快照生成插件可见的 Surface 样式。
    pub fn from_theme(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            panel_bg: color(palette.panel_bg),
            surface: color(palette.surface),
            text: color(palette.text),
            text_muted: color(palette.text_muted),
            border: color(palette.border),
            badge_neutral: color(palette.text_muted),
            badge_info: color(palette.accent),
            badge_success: color(palette.success),
            badge_warning: color(palette.warning),
            badge_danger: color(palette.danger),
            primary: color(palette.accent),
            primary_fg: color(palette.accent_fg),
            accent: color(palette.accent),
            accent_fg: color(palette.accent_fg),
            danger: color(palette.danger),
            success: color(palette.success),
            warning: color(palette.warning),
            radius_row: snapshot.pack.radii.result,
            radius_card: snapshot.pack.radii.card,
            radius_button: snapshot.pack.radii.button,
            radius_input: snapshot.pack.radii.input,
            radius_result: snapshot.pack.radii.result,
            ..Self::default()
        }
    }

    /// 按按钮语义色调解析出（背景色, 前景色）。
    pub fn button_colors(&self, tone: ButtonTone) -> ((u8, u8, u8, u8), (u8, u8, u8, u8)) {
        match tone {
            ButtonTone::Primary => (self.primary, self.primary_fg),
            ButtonTone::Danger => (self.badge_danger, self.panel_bg),
            ButtonTone::Neutral => (self.surface, self.text),
        }
    }
}

/// 按字符（而非字节）安全截断文本：超长时保留前 `max - 1` 个字符再追加 `…`，
/// 使最终长度不超过 `max` 个字符。
///
/// 仅在 UTF-8 字符边界切分，绝不会从多字节字符中间切断，也不会 panic。
/// 渲染层用它防止超长文本撑破布局。
pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// 估算 Surface 的原始高度（不做面板 max clamp；调用方再 clamp）。
pub fn estimate_height(content: &SurfaceContent, style: &SurfaceStyle) -> f32 {
    let mut total = 0.0;
    for (i, node) in content.body.iter().enumerate() {
        if i > 0 {
            total += style.section_gap;
        }
        total += node_height(node, style);
    }
    total
}

fn node_height(node: &SurfaceNode, style: &SurfaceStyle) -> f32 {
    match node {
        SurfaceNode::Heading { .. } => style.line_height * 1.25,
        SurfaceNode::Text { text, .. } => {
            let lines = ((text.chars().count() as f32) / 28.0).ceil().max(1.0);
            style.line_height * lines
        }
        SurfaceNode::KeyValue { .. } => style.line_height,
        SurfaceNode::Badge { .. } => style.line_height,
        SurfaceNode::List { items, .. } => {
            let rows: f32 = items
                .iter()
                .map(|it| {
                    style.line_height * if it.subtitle.is_some() { 1.6 } else { 1.0 }
                        + if it.badge.is_some() {
                            style.line_height
                        } else {
                            0.0
                        }
                })
                .sum();
            rows + (items.len().saturating_sub(1) as f32) * style.row_gap
        }
        SurfaceNode::Divider { .. } => 1.0,
        SurfaceNode::Spacer { size, .. } => match size {
            SpacerSize::Sm => 6.0,
            SpacerSize::Md => 12.0,
            SpacerSize::Lg => 24.0,
        },
        SurfaceNode::Section {
            title, children, ..
        } => {
            let mut h = 0.0;
            if title.is_some() {
                h += style.line_height * 1.1 + style.section_gap;
            }
            for (i, c) in children.iter().enumerate() {
                if i > 0 {
                    h += style.section_gap;
                }
                h += node_height(c, style);
            }
            h
        }
        SurfaceNode::Row { children, .. } => children
            .iter()
            .map(|c| node_height(c, style))
            .fold(0.0_f32, f32::max),
        SurfaceNode::Column { children, .. } => {
            children.iter().map(|c| node_height(c, style)).sum::<f32>()
                + (children.len().saturating_sub(1) as f32) * style.section_gap
        }
        SurfaceNode::Input { .. } | SurfaceNode::Button { .. } | SurfaceNode::Checkbox { .. } => {
            40.0
        }
        SurfaceNode::TextArea { rows, .. } => {
            style.line_height * ((*rows).unwrap_or(3).max(1) as f32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{SurfaceContent, SurfaceNode};

    fn content(body: Vec<SurfaceNode>) -> SurfaceContent {
        SurfaceContent {
            schema_version: 1,
            title: None,
            body,
        }
    }

    #[test]
    fn surface_style_follows_snapshot_palette_and_radii() {
        let snapshot = flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark);
        let style = SurfaceStyle::from_theme(&snapshot);
        assert_eq!(style.panel_bg, (28, 28, 31, 255));
        assert_eq!(style.accent, (76, 141, 255, 255));
        assert_eq!(style.radius_input, 13.0);
        assert_eq!(style.radius_button, 10.0);
    }

    #[test]
    fn truncate_keeps_short_text_unchanged() {
        assert_eq!(truncate_chars("hello", 10), "hello");
        assert_eq!(truncate_chars("", 0), "");
    }

    #[test]
    fn truncate_at_exact_limit_is_unchanged() {
        let s = "a".repeat(10);
        assert_eq!(truncate_chars(&s, 10), s);
    }

    #[test]
    fn truncate_long_ascii_appends_ellipsis_within_limit() {
        let s = "a".repeat(50);
        let out = truncate_chars(&s, 10);
        assert_eq!(out.chars().count(), 10);
        assert!(out.ends_with('…'));
        assert_eq!(out, format!("{}…", "a".repeat(9)));
    }

    #[test]
    fn truncate_is_char_safe_for_multibyte() {
        // 每个汉字 3 字节；按字节切会 panic / 产生乱码，这里必须按字符切。
        let s = "系统信息".repeat(10); // 40 个字符
        let out = truncate_chars(&s, 5);
        assert_eq!(out.chars().count(), 5);
        assert!(out.ends_with('…'));
        // 输出仍是合法 UTF-8（String 本身保证），且没有替换字符。
        assert!(!out.contains('\u{FFFD}'));
    }

    #[test]
    fn empty_content_is_zero_height() {
        assert_eq!(
            estimate_height(&content(vec![]), &SurfaceStyle::default()),
            0.0
        );
    }

    #[test]
    fn more_items_are_taller() {
        let one = content(vec![SurfaceNode::Heading {
            id: None,
            text: "a".into(),
        }]);
        let three = content(vec![
            SurfaceNode::Heading {
                id: None,
                text: "a".into(),
            },
            SurfaceNode::KeyValue {
                id: None,
                key: "k".into(),
                value: "v".into(),
            },
            SurfaceNode::Text {
                id: None,
                text: "hello".into(),
                muted: false,
            },
        ]);
        let s = SurfaceStyle::default();
        assert!(estimate_height(&three, &s) > estimate_height(&one, &s));
    }

    #[test]
    fn list_grows_per_item() {
        let s = SurfaceStyle::default();
        let item = flick_domain::ListItem {
            id: None,
            title: "t".into(),
            subtitle: None,
            value: None,
            badge: None,
        };
        let a = content(vec![SurfaceNode::List {
            id: None,
            items: vec![item.clone()],
        }]);
        let b = content(vec![SurfaceNode::List {
            id: None,
            items: vec![item.clone(), item],
        }]);
        assert!(estimate_height(&b, &s) > estimate_height(&a, &s));
    }

    #[test]
    fn interactive_nodes_have_sensible_heights() {
        let s = SurfaceStyle::default();
        let input = SurfaceNode::Input {
            id: "i".into(),
            value: String::new(),
            placeholder: None,
        };
        let button = SurfaceNode::Button {
            id: "b".into(),
            label: "ok".into(),
            tone: ButtonTone::Neutral,
        };
        let check = SurfaceNode::Checkbox {
            id: "c".into(),
            checked: true,
            label: "x".into(),
        };
        assert_eq!(estimate_height(&content(vec![input]), &s), 40.0);
        assert_eq!(estimate_height(&content(vec![button]), &s), 40.0);
        assert_eq!(estimate_height(&content(vec![check]), &s), 40.0);
    }

    #[test]
    fn textarea_height_uses_rows() {
        let s = SurfaceStyle::default();
        let ta = SurfaceNode::TextArea {
            id: "t".into(),
            value: String::new(),
            placeholder: None,
            rows: Some(4),
        };
        assert_eq!(estimate_height(&content(vec![ta]), &s), s.line_height * 4.0);
    }

    #[test]
    fn button_colors_follow_tone() {
        let s = SurfaceStyle::default();
        assert_eq!(
            s.button_colors(ButtonTone::Primary),
            (s.primary, s.primary_fg)
        );
        assert_eq!(
            s.button_colors(ButtonTone::Danger),
            (s.badge_danger, s.panel_bg)
        );
        assert_eq!(s.button_colors(ButtonTone::Neutral), (s.surface, s.text));
    }
}
