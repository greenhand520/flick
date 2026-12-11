//! 面板底栏的数据模型（无 gpui 依赖）。
//!
//! 底栏分三格：左 1/4 状态、中 1/2 信息、右 1/4 帮助。内容来源有两种：
//! - 搜索模式：由外壳根据当前结果与提示现算（不经过本模块的回调）；
//! - Surface 模式：插件经 [`crate::native::NativeSurfaceHost`] 的三个回调写入。
//!
//! 是否显示底栏在创建 Surface 之前由 `NativeSurfaceMeta::footer` 声明，
//! 运行期不可切换。

/// 底栏文案的语气，决定染色。
///
/// 语气只有三档：`Info` 用默认（muted）文字色，`Warning` 用主题 warning，
/// `Error` 用主题 danger。帮助格忽略语气，恒用默认色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FooterTone {
    /// 普通信息：默认 muted 文字色。
    #[default]
    Info,
    /// 警告：主题 `warning` 色。
    Warning,
    /// 错误：主题 `danger` 色。
    Error,
}

/// 底栏某一格的内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FooterSlot {
    /// 显示的单行文本；过长时由渲染层截断并省略。
    pub text: String,
    /// 语气。
    pub tone: FooterTone,
}

impl FooterSlot {
    /// 普通信息。
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: FooterTone::Info,
        }
    }

    /// 警告。
    pub fn warning(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: FooterTone::Warning,
        }
    }

    /// 错误。
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: FooterTone::Error,
        }
    }
}

/// 底栏三格内容；`None` 表示该格留空（不渲染占位符）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceFooter {
    /// 左格：状态 / 结果。
    pub status: Option<FooterSlot>,
    /// 中格：信息（报错、警告）。
    pub message: Option<FooterSlot>,
    /// 右格：快捷键 / 短帮助；渲染时一律用默认色，忽略 tone。
    pub hint: Option<FooterSlot>,
}

impl SurfaceFooter {
    /// 三格是否都为空（此时不渲染底栏）。
    pub fn is_empty(&self) -> bool {
        self.status.is_none() && self.message.is_none() && self.hint.is_none()
    }

    /// 清空全部三格。
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_empty() {
        let footer = SurfaceFooter::default();
        assert!(footer.is_empty());
        assert_eq!(FooterTone::default(), FooterTone::Info);
    }

    #[test]
    fn any_slot_makes_it_non_empty() {
        let footer = SurfaceFooter {
            hint: Some(FooterSlot::info("esc 关闭")),
            ..Default::default()
        };
        assert!(!footer.is_empty());

        let mut footer = SurfaceFooter {
            status: Some(FooterSlot::error("失败")),
            ..Default::default()
        };
        assert!(!footer.is_empty());
        footer.clear();
        assert!(footer.is_empty());
    }

    #[test]
    fn constructors_pick_tone() {
        assert_eq!(FooterSlot::info("a").tone, FooterTone::Info);
        assert_eq!(FooterSlot::warning("a").tone, FooterTone::Warning);
        assert_eq!(FooterSlot::error("a").tone, FooterTone::Error);
    }
}
