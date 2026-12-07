//! 插件间能力（Capability）模型：提供、依赖与调用请求（Phase 5）。
//!
//! 能力是插件对外暴露的**稳定接口**，调用方只声明依赖并传输入，
//! 不感知提供方的 Action、Surface 或实现语言。

use serde::{Deserialize, Serialize};

use crate::action::ActionOutcome;
use crate::action::ActionInput;
use crate::plugin::DependencyRequirement;
use crate::schema::InputSchema;

/// 能力标识：`<namespace>.<name>`。
///
/// 规则：trim 后不得为空、不得含空白、不得以点开头或结尾、不得含连续 `..`。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CapabilityId(String);

impl CapabilityId {
    /// 校验并构造能力标识。
    pub fn new(raw: impl Into<String>) -> Option<Self> {
        let value = raw.into().trim().to_string();
        if value.is_empty()

            || value.chars().any(char::is_whitespace)
            || value.starts_with('.')
            || value.ends_with('.')
            || value.contains("..")
        {
            return None;
        }
        Some(Self(value))
    }

    /// 静态能力标识（编译期常量使用；不做校验）。
    pub fn from_static(value: &'static str) -> Self {
        Self(value.to_string())
    }

    /// 原字符串。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CapabilityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// 能力主版本：`^1` 只要求调用方与提供方 major 相等。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityVersion {
    /// 主版本号。
    pub major: u32,
}

impl CapabilityVersion {
    /// 构造主版本。
    pub fn new(major: u32) -> Self {
        Self { major }
    }

    /// 与另一个版本的主版本是否兼容。
    pub fn is_compatible_with(self, other: Self) -> bool {
        self.major == other.major
    }
}

/// 能力声明：由提供方插件写在 `manifest.capabilities`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    /// 能力标识。
    pub id: CapabilityId,
    /// 主版本。
    pub version: CapabilityVersion,
    /// 展示名（诊断与插件页使用）。
    pub title: String,
    /// 说明。
    pub description: String,
    /// 输入结构；宿主据此校验。
    pub input_schema: InputSchema,
    /// 是否允许其它插件调用；false 表示只给宿主或自身使用。
    pub plugin_callable: bool,
}

/// 能力依赖：由调用方插件写在 `manifest.capability_dependencies`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityDependency {
    /// 依赖的能力标识。
    pub id: CapabilityId,
    /// 必需或可选。
    pub requirement: DependencyRequirement,
    /// 期望的主版本；`None` 表示不限制。
    #[serde(default)]
    pub version: Option<CapabilityVersion>,
}

/// 一次能力调用请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityRequest {
    /// 目标能力。
    pub capability: CapabilityId,
    /// 输入参数。
    pub input: ActionInput,
}

/// 一次能力调用结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityResponse {
    /// 统一结果（文本/结构/错误等）。
    pub output: ActionOutcome,
}

/// 插件侧的能力调用入口。
///
/// 插件从 [`crate::PluginContext::capability_invoker`] 取到一个调用器，
/// 只能表达「调用哪个能力、传什么输入」；调用方身份由宿主绑定，
/// 插件无法冒充别的插件去绕过依赖声明。
#[async_trait::async_trait]
pub trait CapabilityInvoker: Send + Sync {
    /// 以当前上下文所属插件的身份调用一个能力。
    async fn invoke(
        &self,
        capability: CapabilityId,
        input: ActionInput,
    ) -> Result<ActionOutcome, CapabilityError>;
}

/// 能力解析/调用错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CapabilityError {
    /// 没有提供方注册该能力。
    UnknownCapability {
        /// 能力标识。
        id: String,
    },
    /// 主版本不兼容。
    VersionMismatch {
        /// 能力标识。
        id: String,
        /// 调用方要求的主版本。
        requested: u32,
        /// 提供方的主版本。
        provided: u32,
    },
    /// 调用方未在 manifest 中声明该能力依赖。
    NotDeclared {
        /// 调用方插件 id。
        caller: String,
        /// 能力标识。
        capability: String,
    },
    /// 提供方声明为不可被其它插件调用。
    NotCallable {
        /// 能力标识。
        id: String,
    },
    /// 提供方不可用（依赖不满足/已移除）。
    ProviderUnavailable {
        /// 提供方插件 id。
        plugin_id: String,
    },
    /// 输入不满足输入结构。
    InvalidInput {
        /// 失败原因。
        message: String,
    },
    /// 调用超时。
    TimedOut {
        /// 能力标识。
        id: String,
    },
    /// 能力调用嵌套过深（疑似递归）。
    DepthExceeded {
        /// 已用的调用层数。
        depth: u32,
    },
}

impl std::fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCapability { id } => write!(f, "未知能力：{id}"),
            Self::VersionMismatch {
                id,
                requested,
                provided,
            } => write!(f, "能力 {id} 主版本不兼容：需要 {requested}，提供 {provided}"),
            Self::NotDeclared { caller, capability } => {
                write!(f, "插件 {caller} 未声明能力依赖 {capability}")
            }
            Self::NotCallable { id } => write!(f, "能力 {id} 不允许插件间调用"),
            Self::ProviderUnavailable { plugin_id } => {
                write!(f, "能力提供方不可用：{plugin_id}")
            }
            Self::InvalidInput { message } => write!(f, "能力输入非法：{message}"),
            Self::TimedOut { id } => write!(f, "能力 {id} 调用超时"),
            Self::DepthExceeded { depth } => {
                write!(f, "能力调用嵌套过深（{depth} 层），疑似递归")
            }
        }
    }
}

impl std::error::Error for CapabilityError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_id_rejects_invalid_shapes() {
        assert!(CapabilityId::new("  ").is_none());
        assert!(CapabilityId::new("a b").is_none());
        assert!(CapabilityId::new(".a").is_none());
        assert!(CapabilityId::new("a.").is_none());
        assert!(CapabilityId::new("a..b").is_none());
        assert_eq!(
            CapabilityId::new(" com.flick.ocr.recognize ").unwrap().as_str(),
            "com.flick.ocr.recognize"
        );
    }

    #[test]
    fn capability_version_compatibility_is_major_equality() {
        assert!(CapabilityVersion::new(1).is_compatible_with(CapabilityVersion::new(1)));
        assert!(!CapabilityVersion::new(1).is_compatible_with(CapabilityVersion::new(2)));
    }

    #[test]
    fn depth_exceeded_message_names_the_layer() {
        let error = CapabilityError::DepthExceeded { depth: 9 };
        let message = error.to_string();
        assert!(message.contains('9'), "message: {message}");
    }

    #[test]
    fn capability_error_is_displayable() {
        let error = CapabilityError::NotCallable {
            id: "com.flick.x".into(),
        };
        assert!(error.to_string().contains("com.flick.x"));
    }
}
