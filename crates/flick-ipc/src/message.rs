//! IPC 协议消息类型。
//!
//! Flick IPC 协议在 Unix 域套接字上使用简单的请求/响应模型。
//! 每条消息都是一个长度前缀的 MessagePack 帧（参见 [`crate::codec`]）。

use serde::{Deserialize, Serialize};

/// 当前协议版本。线格式变更时递增。
pub const IPC_PROTOCOL_VERSION: u16 = 7;

// ─── 信封 ─────────────────────────────────────────────────────────────────────

/// 从客户端 → 服务端发送的请求信封。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequestEnvelope {
    pub protocol_version: u16,
    pub request_id: String,
    pub command: IpcCommand,
}

/// 从服务端 → 客户端发送的响应信封。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponseEnvelope {
    pub protocol_version: u16,
    pub request_id: String,
    pub result: IpcResult,
}

// ─── 命令 ─────────────────────────────────────────────────────────────────────

/// 客户端可以发出的 IPC 命令。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
#[serde(rename_all = "snake_case")]
pub enum IpcCommand {
    /// 切换 Flick UI 的可见性。
    Toggle,
    /// 通过 ID 触发特定动作，并带有可选的文本输入。
    ///
    /// 兼容入口：等价于构造一个 Action 目标的 [`IpcCommand::Invoke`]。
    Trigger {
        action_id: String,
        text: String,
        /// 动作打开 Surface 时是否把窗口显示出来。
        ///
        /// 缺省为 `false`，旧客户端不带该字段时行为不变。
        #[serde(default)]
        window: bool,
        /// 只取动作产出的数据，不打开窗口。
        ///
        /// 与 `window` 同时为 `true` 时以 `window` 为准（窗口照开，
        /// 数据随响应返回），即「数据 + 窗口」。
        #[serde(default)]
        data_only: bool,
    },
    /// 执行一次统一调用（Action 或 Surface 目标）。
    ///
    /// 协议 v6 起 CLI 与搜索面板共用同一目标模型，由守护进程的
    /// `InvocationService` 翻译为具体执行路径。
    Invoke {
        /// 调用目标：Action（含输入与声明字段）或 Surface（含参数）。
        target: flick_domain::InvocationTarget,
        /// 目标打开 Surface 时是否把窗口显示出来。
        ///
        /// 缺省为 `false`：调用只回传结果，不动 UI（脚本/自动化取数据）。
        /// 为 `true` 时守护进程先唤起面板，再把打开的 Surface 投递过去，
        /// 因此 `flick invoke --action ... --window` 能纯命令行调试插件窗口。
        /// 旧客户端不带该字段时按 `false` 处理，协议版本无需变化。
        #[serde(default)]
        window: bool,
        /// 只取动作产出的数据，不打开窗口。
        ///
        /// 动作返回 `ActionOutcome::OpenSurface` 时原样回传
        /// （`surface_id` 与 `params`），但不创建 Surface 会话、不渲染。
        /// 与 `window` 同时为 `true` 时以 `window` 为准。
        #[serde(default)]
        data_only: bool,
    },
    /// 查询守护进程状态。
    Status,
    /// 运行诊断。
    Doctor,
    /// 使用首选的按键触发器（重新）配置全局快捷键。
    ShortcutsConfigure { preferred_trigger: String },
    /// 重新连接到快捷键 Portal。
    ShortcutsReconnect,
    /// 优雅地关闭守护进程。
    Shutdown,
    /// 直接显示搜索面板（绕过 Portal）。
    Show,
    /// 直接隐藏搜索面板。
    Hide,
    /// 列出某个命名空间下的设置值。
    SettingsList { namespace: String },
    /// 读取单个设置项。
    SettingsGet { key: String },
    /// 写入单个设置项。
    SettingsSet {
        key: String,
        value: flick_domain::settings::SettingValue,
    },
    /// 重置单个设置项（`key`）或整个命名空间（`namespace`）；二者必须且只能给一个。
    SettingsReset {
        key: Option<String>,
        namespace: Option<String>,
    },
    /// 搜索（返回 `SearchResult` 数组，供 CLI 表格/JSON 输出）。
    Search { query: String },
    /// 列出全部全局快捷键绑定。
    HotkeysList,
    /// 新增或覆盖一条快捷键绑定。
    HotkeySet {
        /// 绑定 id；缺省时由宿主生成。
        #[serde(default)]
        id: Option<String>,
        /// 快捷键，例如 `Ctrl+Alt+D`。
        shortcut: String,
        /// 触发后执行的目标。
        target: flick_domain::InvocationTarget,
        /// 展示标签。
        #[serde(default)]
        label: String,
    },
    /// 删除一条快捷键绑定。
    HotkeyRemove { id: String },
}

// ─── 结果 ─────────────────────────────────────────────────────────────────────

/// 分派一条 IPC 命令的结果。
///
/// 采用「相邻标记」（`{"result": "ok", "value": ...}`）而不是内部标记：
/// 内部标记下 `Ok` 的载荷只能是 map，MessagePack 无法编码数组载荷
/// （`search`、`Data` 返回列表时会直接编码失败）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
pub enum IpcResult {
    Ok(serde_json::Value),
    Error { code: IpcErrorCode, message: String },
}

impl IpcResult {
    /// 用于构造成功结果的便捷构造函数。
    pub fn ok(value: serde_json::Value) -> Self {
        Self::Ok(value)
    }

    /// 用于构造错误结果的便捷构造函数。
    pub fn error(code: IpcErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }
}

// ─── 错误码 ───────────────────────────────────────────────────────────────────

/// IPC 错误的机器可读错误码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    /// 守护进程未运行，或套接字不可达。
    DaemonUnavailable,
    /// 客户端的协议版本与服务端的不匹配。
    ProtocolVersionMismatch,
    /// 该命令无法识别。
    UnknownCommand,
    /// 在注册表中未找到请求的动作 ID。
    ActionNotFound,
    /// 命令负载未通过校验。
    InvalidInput,
    /// 目标动作缺少必填参数，需要用户补齐后重新提交。
    NeedsInput,
    /// 所需的图形桌面会话或 Portal 不可用。
    DesktopUnavailable,
    /// 发生了意外的内部错误。
    Internal,
    /// 该调用被取消。
    Cancelled,
    /// 该动作已有一次调用在执行中。
    Busy,
    /// 设置系统不可用（守护进程启动时未能打开设置存储）。
    SettingsUnavailable,
}

impl IpcErrorCode {
    /// 机器可读的错误码字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DaemonUnavailable => "daemon_unavailable",
            Self::ProtocolVersionMismatch => "protocol_version_mismatch",
            Self::UnknownCommand => "unknown_command",
            Self::ActionNotFound => "action_not_found",
            Self::InvalidInput => "invalid_input",
            Self::NeedsInput => "needs_input",
            Self::DesktopUnavailable => "desktop_unavailable",
            Self::Internal => "internal",
            Self::Cancelled => "cancelled",
            Self::Busy => "busy",
            Self::SettingsUnavailable => "settings_unavailable",
        }
    }
}
