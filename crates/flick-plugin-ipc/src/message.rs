//! 插件进程 ↔ 宿主的线协议。
//!
//! 帧格式直接复用 [`flick_ipc::codec`]（4 字节大端长度前缀 + MessagePack）：
//! 宿主已经为它写过长度上限与错误分类，再造一套只会多一处不一致。
//!
//! 两个枚举方向是刻意分开的——插件发 `PluginMessage`，宿主发 `HostMessage`。
//! 读侧各读各的类型，不靠一个泛型 `recv` 加匹配，类型搞混在编译期就能发现。

use std::collections::BTreeMap;

use flick_domain::{
    ActionOutcome, NativeSurfaceMeta, SurfaceSessionId, ThemeSnapshot, WindowControlStyle,
};
use flick_plugin_protocol::{FooterSlot, HostCall, SurfaceStyle};
use serde::{Deserialize, Serialize};

/// 底栏三格（左 / 中 / 右）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FooterSlotKind {
    /// 左格：状态 / 结果数量。
    Status,
    /// 中格：信息（报错、警告）。
    Message,
    /// 右格：快捷键 / 短帮助。
    Hint,
}

/// 插件 → 宿主。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMessage {
    /// 连接建立后的第一条：自我介绍与自带 Surface 元数据。
    Hello {
        /// 插件 id，必须与宿主发起的启动请求一致。
        plugin_id: String,
        /// `(surface_id, 元数据)`；顺序即插件推荐的排序。
        surfaces: Vec<(String, NativeSurfaceMeta)>,
    },
    /// 对 [`HostMessage::Call`] 的应答，`seq` 必须原样回填。
    CallResult {
        /// 与请求相同的序号。
        seq: u64,
        /// 成功为空；失败带人类可读的原因。
        result: Result<(), String>,
    },
    /// 插件请求宿主为该窗口做点什么。
    Request {
        /// 窗口会话 id。
        session_id: SurfaceSessionId,
        /// 要做的事。
        request: PluginRequest,
    },
    /// 推底栏某一格；`None` 清空该格。
    Footer {
        /// 窗口会话 id，由宿主在打开窗口时分配。
        session_id: SurfaceSessionId,
        /// 左 / 中 / 右。
        slot: FooterSlotKind,
        /// 内容。
        value: Option<FooterSlot>,
    },
    /// 请求宿主重绘。
    ///
    /// 用带一个空载荷的元组变体而不是纯单元变体：MessagePack 的外部标记下，
    /// 纯单元变体编成裸字符串，与带数据的变体（单键 map）在解码器里走了两条
    /// 不同的分支，混在同一个枚举里会解不出来。
    Invalidate(()),
}

/// 插件请求宿主为该窗口做的事。
///
/// 与 [`HostCall`] 分开：那一组是「插件要宿主代劳一件**有权限含义**的事」，
/// 宿主可以拒绝、要结果；这里全是窗口层面的控制（关掉、跳转、改大小、报
/// 提示），一次投递即完成，不分成功失败。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginRequest {
    /// 关闭当前窗口。
    CloseWindow,
    /// 跳到本插件内的另一个 Surface。
    Navigate {
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 的参数。
        params: BTreeMap<String, String>,
    },
    /// 回到上一页。
    Back,
    /// 调整窗口尺寸；`None` 表示该方向不约束。
    Resize {
        /// 最小尺寸。
        min: Option<(f32, f32)>,
        /// 最大尺寸。
        max: Option<(f32, f32)>,
    },
    /// 窗口内的提示条；`None` 收起。
    Notice {
        /// 提示文字。
        text: Option<String>,
    },
    /// 请宿主代劳一次有权限含义的调用，结果走 [`HostMessage::Outcome`]。
    Call {
        /// 要宿主做的事。
        call: HostCall,
    },
}

/// 宿主 → 插件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostMessage {
    /// 连接接纳，随后插件才应发 [`PluginMessage::Hello`]。
    Welcome {
        /// 宿主版本，插件可据此降级。
        host_version: String,
    },
    /// 投递一次宿主调用；插件必须用同 `seq` 的 `CallResult` 应答。
    Call {
        /// 序号，由宿主递增。
        seq: u64,
        /// 调用内容。
        call: HostCall,
    },
    /// 打开（或复用）一个窗口；`session_id` 由宿主分配。
    OpenWindow {
        /// 窗口会话 id。
        session_id: SurfaceSessionId,
        /// 该 Surface 是否需要搜索框。
        needs_search: bool,
        /// 要渲染的 Surface id（插件自己的）。
        surface: String,
        /// Surface 参数。
        params: BTreeMap<String, String>,
        /// 当前主题。
        theme: ThemeSnapshot,
        /// 两侧共用的视觉方式。
        style: SurfaceStyle,
        /// 窗口控制按钮风格。
        window_controls: WindowControlStyle,
        /// 是否显示底栏。
        footer: bool,
    },
    /// 关闭窗口。
    CloseWindow {
        /// 窗口会话 id。
        session_id: SurfaceSessionId,
    },
    /// 搜索框文本变化。
    Query {
        /// 窗口会话 id。
        session_id: SurfaceSessionId,
        /// 新文本（可能是空串）。
        text: String,
    },
    /// action 结果回填。
    Outcome {
        /// 窗口会话 id。
        session_id: SurfaceSessionId,
        /// 结果。装箱，免得「结果比普通消息大得多」把整个枚举撑大。
        outcome: Box<ActionOutcome>,
    },
    /// 主题 / 窗口控制风格变化。
    SetTheme {
        /// 新主题。
        theme: ThemeSnapshot,
        /// 新的窗口控制按钮风格。
        window_controls: WindowControlStyle,
    },
    /// 宿主准备退出：插件应尽快收尾并断开。
    ///
    /// 同 [`PluginMessage::Invalidate(())`]，用空载荷的元组变体保持编码形态一致。
    Shutdown(()),
}

/// 线协议错误。
#[derive(Debug, thiserror::Error)]
pub enum WireError {
    /// 对端已挂断。插件退出走这条路径是常规情况，调用方不该当故障报错。
    #[error("插件连接已关闭")]
    Closed,
    /// 套接字读写失败。
    #[error("io 错误：{0}")]
    Io(#[from] std::io::Error),
    /// 帧编解码失败（超长、格式不符等）。对端协议不兼容或已损坏。
    #[error("编解码错误：{0}")]
    Codec(#[from] flick_ipc::codec::CodecError),
    /// 连上来的进程没有通过自报家门校验。多半是本地有别的进程冒充插件。
    #[error("插件未通过连接校验：{0}")]
    Rejected(String),
}

#[cfg(test)]
mod tests {
    use super::{FooterSlotKind, HostMessage, PluginMessage, PluginRequest};
    use flick_domain::SurfaceSessionId;
    use flick_plugin_protocol::{FooterSlot, HostCall};

    /// 走一条与 [`crate::Connection`] 相同的路径：`encode` 给出**带长度前缀**的
    /// 整帧，`decode` 只接裸负载。把整帧直接喂给 `decode` 会把前缀当成
    /// MessagePack 数据，解出乱码。
    fn round_trip<T>(message: &T) -> T
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let frame = flick_ipc::codec::encode(message).expect("编码");
        flick_ipc::codec::decode(&frame[4..]).expect("解码")
    }

    /// 「宿主请插件跑动作」也要能过线，方向不能混进 `HostCall` 那组。
    #[test]
    fn run_action_survives_the_codec() {
        let message = HostMessage::Call {
            seq: 5,
            call: HostCall::RunAction {
                action: "flick.builtin.symbol.emoji.open".into(),
            },
        };
        assert_eq!(round_trip::<HostMessage>(&message), message);
    }

    /// 宿主调用经 codec 往返后仍是同一条调用。
    #[test]
    fn host_message_round_trips_through_the_codec() {
        let message = HostMessage::Call {
            seq: 7,
            call: HostCall::OpenUrl {
                url: "https://example.com".into(),
            },
        };
        let decoded = round_trip::<HostMessage>(&message);
        match decoded {
            HostMessage::Call { seq, call } => {
                assert_eq!(seq, 7);
                assert_eq!(
                    call,
                    HostCall::OpenUrl {
                        url: "https://example.com".into()
                    }
                );
            }
            other => panic!("意外的消息变体：{other:?}"),
        }
    }

    /// 底栏写入跨进程后槽位与语气都不变——线上丢了语气就等于丢了报错的红字。
    #[test]
    fn plugin_message_round_trips_through_the_codec() {
        let message = PluginMessage::Footer {
            session_id: SurfaceSessionId::new(),
            slot: FooterSlotKind::Message,
            value: Some(FooterSlot::error("打不开")),
        };
        let decoded = round_trip::<PluginMessage>(&message);
        assert_eq!(decoded, message);
    }

    /// `Result<(), String>` 的失败分支也要能过线。
    #[test]
    fn call_result_failure_round_trips() {
        let message = PluginMessage::CallResult {
            seq: 9,
            result: Err("未知 action".into()),
        };
        let decoded = round_trip::<PluginMessage>(&message);
        assert_eq!(decoded, message);
    }

    /// 插件反向请求宿主（`SurfaceHost::call` 的进程外形态）要能过线：
    /// 这是插件唯一能主动触发宿主能力的通道。
    #[test]
    fn plugin_request_round_trips() {
        let message = PluginMessage::Request {
            session_id: SurfaceSessionId::new(),
            request: PluginRequest::Call {
                call: HostCall::OpenUrl {
                    url: "https://example.com".into(),
                },
            },
        };
        let decoded = round_trip::<PluginMessage>(&message);
        assert_eq!(decoded, message);
    }

    /// 窗口级命令（不带权限语义的那一半）也要过线。
    #[test]
    fn plugin_window_request_round_trips() {
        let message = PluginMessage::Request {
            session_id: SurfaceSessionId::new(),
            request: PluginRequest::Navigate {
                surface_id: "detail".into(),
                params: [("id".to_string(), "7".to_string())].into(),
            },
        };
        let decoded = round_trip::<PluginMessage>(&message);
        assert_eq!(decoded, message);
    }
}
