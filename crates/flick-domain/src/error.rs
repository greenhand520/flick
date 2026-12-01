//! 动作执行的结构化错误模型。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 动作调用或系统操作期间可能发生的错误。
///
/// 每个变体都带有稳定的机器可读 `code`，以及
/// 不会泄露内部细节的用户安全 `message`。
#[derive(Debug, Clone, PartialEq, Error, Serialize, Deserialize)]
pub enum ActionError {
    #[error("unknown action: {action_id}")]
    UnknownAction { action_id: String },

    #[error("invalid input: {message}")]
    InvalidInput { message: String },

    #[error("deadline exceeded for invocation")]
    DeadlineExceeded,

    #[error("invocation was cancelled")]
    Cancelled,

    /// 该动作已有一次调用在执行中，本次请求被拒绝（并发策略为 `Exclusive`）。
    #[error("action is already running: {action_id}")]
    Busy { action_id: String },

    #[error("action unavailable: {reason}")]
    Unavailable { reason: String },

    #[error("unsupported session: {reason}")]
    UnsupportedSession { reason: String },

    #[error("internal error: {message}")]
    Internal { message: String },
}

impl ActionError {
    /// 供 IPC/JSON 使用者使用的稳定的机器可读错误码。
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownAction { .. } => "UNKNOWN_ACTION",
            Self::InvalidInput { .. } => "INVALID_INPUT",
            Self::DeadlineExceeded => "DEADLINE_EXCEEDED",
            Self::Cancelled => "CANCELLED",
            Self::Busy { .. } => "BUSY",
            Self::Unavailable { .. } => "UNAVAILABLE",
            Self::UnsupportedSession { .. } => "UNSUPPORTED_SESSION",
            Self::Internal { .. } => "INTERNAL",
        }
    }

    /// 用户安全的消息（不包含 D-Bus 路径、套接字地址或原始上下文）。
    pub fn user_message(&self) -> String {
        match self {
            Self::UnknownAction { action_id } => {
                format!("Unknown action: {action_id}")
            }
            Self::InvalidInput { message } => message.clone(),
            Self::DeadlineExceeded => "The operation timed out.".into(),
            Self::Cancelled => "The operation was cancelled.".into(),
            // 不暴露 action id：与既有 user_message 的「不泄露内部细节」风格一致。
            Self::Busy { .. } => "This action is already running.".into(),
            Self::Unavailable { reason } => {
                format!("Action unavailable: {reason}")
            }
            Self::UnsupportedSession { reason } => {
                format!("Unsupported session: {reason}")
            }
            Self::Internal { .. } => "An internal error occurred.".into(),
        }
    }
}
