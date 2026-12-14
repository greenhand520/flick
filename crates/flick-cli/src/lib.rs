//! `flick-cli` 库：可测试的 CLI 逻辑。
//!
//! 将参数解析、IPC 通信和输出格式化
//! 与 `main()` 入口点分离，以便各自独立测试。

/// 不经守护进程直接开插件窗口的那条路，实现在 `flick-plugin-dev` 里。
///
/// 那份代码只用到插件仓库自己拥有的东西（进程句柄、消息枚举、主题取值、安装
/// 路径约定），所以搬出去之后，只 clone 插件仓库的人也能用它调插件。
pub mod direct {
    pub use flick_plugin_dev::*;
}

use flick_ipc::message::*;
use flick_ipc::unix::UnixSocketClient;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SocketPathError {
    #[error("XDG_RUNTIME_DIR is required; pass --socket for an explicit path")]
    MissingRuntimeDir,
}
/// 从注入的环境查询中解析 Flick 的默认套接字。
///
/// 这有意与守护进程的策略保持一致：未显式指定
/// `--socket` 时，`XDG_RUNTIME_DIR` 必须存在且非空。
pub fn resolve_default_socket_path<F>(get_env: F) -> Result<PathBuf, SocketPathError>
where
    F: FnOnce(&str) -> Option<String>,
{
    let runtime_dir = get_env("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .ok_or(SocketPathError::MissingRuntimeDir)?;
    Ok(PathBuf::from(runtime_dir).join("flick").join("flick.sock"))
}

/// 未指定时的默认套接字路径。
pub fn default_socket_path() -> Result<PathBuf, SocketPathError> {
    resolve_default_socket_path(|key| std::env::var(key).ok())
}

/// 为给定命令构建 IPC 请求信封。
pub fn build_request(command: IpcCommand) -> IpcRequestEnvelope {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    IpcRequestEnvelope {
        protocol_version: IPC_PROTOCOL_VERSION,
        request_id: format!("cli-{}", COUNTER.fetch_add(1, Ordering::Relaxed)),
        command,
    }
}

/// 构造一个 Action 目标的 `Invoke` 命令（协议 v7）。
///
/// 标识符非法时返回可读错误，由调用方决定退出码。默认是完整调用：
/// 动作要开窗口时守护进程会把窗口显示出来，数据随响应一起返回。
pub fn action_invocation(action_id: &str, text: &str) -> Result<IpcCommand, String> {
    invoke_command(Some(action_id), None, None, text, &[], false)
}

/// 构造一次 `Invoke` 命令：Action（带文本与声明字段）或 Surface（带参数）。
///
/// - `data_only = false`：完整调用。动作要开窗口时守护进程先唤起面板，
///   再把打开的 Surface 投递过去，于是纯命令行也能看到插件窗口，响应同时
///   带着 `session_id`/`plugin_id`/`surface_id` 与动作数据。
/// - `data_only = true`：只取数据。Surface 会话照建（标识仍返回），但窗口
///   不会出现在屏幕上，供脚本读 `params` 或动作返回值。
pub fn invoke_command(
    action: Option<&str>,
    surface: Option<&str>,
    plugin_id: Option<&str>,
    text: &str,
    params: &[(String, String)],
    data_only: bool,
) -> Result<IpcCommand, String> {
    Ok(IpcCommand::Invoke {
        target: invoke_target(action, surface, plugin_id, text, params)?,
        data_only,
    })
}

/// 构造快捷键绑定的调用目标。
///
/// `--action` 与 `--surface` 必须且只能给一个；`text` 只对 Action 目标生效；
/// 指定 `--surface` 时必须同时给出 `--plugin-id`（Surface 只在插件内部唯一）。
pub fn hotkey_target(
    action: Option<&str>,
    surface: Option<&str>,
    plugin_id: Option<&str>,
    text: &str,
) -> Result<flick_domain::InvocationTarget, String> {
    invoke_target(action, surface, plugin_id, text, &[])
}

/// 构造调用目标：Action 携带文本输入，Surface 携带插件参数。
pub fn invoke_target(
    action: Option<&str>,
    surface: Option<&str>,
    plugin_id: Option<&str>,
    text: &str,
    params: &[(String, String)],
) -> Result<flick_domain::InvocationTarget, String> {
    match (action, surface) {
        (Some(action), None) => {
            let id = flick_domain::ActionId::new(action).map_err(|error| error.user_message())?;
            // `--param` 在这里是动作 `input_schema` 声明的字段值，
            // 与搜索框文本并行传给插件；未声明 schema 的动作会忽略它。
            let input = flick_domain::ActionInput::plain_text(text)
                .with_fields(params.iter().cloned().collect());
            Ok(flick_domain::InvocationTarget::action_with_input(id, input))
        }
        (None, Some(surface)) => match plugin_id {
            Some(plugin_id) => Ok(flick_domain::InvocationTarget::surface_with_params(
                plugin_id,
                surface,
                params.iter().cloned().collect(),
            )),
            None => Err("--plugin-id is required when --surface is given".into()),
        },
        _ => Err("exactly one of --action or --surface is required".into()),
    }
}

/// 解析重复出现的 `--param key=value`。
pub fn parse_params(raw: &[String]) -> Result<Vec<(String, String)>, String> {
    raw.iter()
        .map(|item| match item.split_once('=') {
            Some((key, value)) if !key.is_empty() => Ok((key.to_string(), value.to_string())),
            _ => Err(format!("--param expects key=value, got {item}")),
        })
        .collect()
}

/// 把 `SearchResult` 数组渲染成人读表格。
pub fn format_search_table(value: &serde_json::Value) -> String {
    let items = value.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return "(无结果)".to_string();
    }
    let mut out = String::from("TITLE\tID\tSCORE\n");
    for item in items {
        let title = item["title"].as_str().unwrap_or("");
        let id = item["id"].as_str().unwrap_or("");
        let score = item["score"].as_f64().unwrap_or(0.0);
        out.push_str(&format!("{title}\t{id}\t{score:.3}\n"));
    }
    out
}

/// 格式化 IPC 结果以供输出。
///
/// 返回 `(output_string, is_stderr, exit_code)`。
pub fn format_result(result: &IpcResult, json_output: bool) -> (String, bool, i32) {
    match result {
        IpcResult::Ok(value) => {
            let output = if json_output {
                serde_json::to_string(&json!({ "ok": value })).unwrap()
            } else {
                format!("{value}")
            };
            (output, false, 0)
        }
        IpcResult::Error { code, message } => {
            let output = if json_output {
                serde_json::to_string(&json!({
                    "error": { "code": code.as_str(), "message": message }
                }))
                .unwrap()
            } else {
                format!("Error: {message}")
            };
            let exit_code = match code {
                IpcErrorCode::DaemonUnavailable => 2,
                IpcErrorCode::ProtocolVersionMismatch => 3,
                IpcErrorCode::DesktopUnavailable => 1,
                _ => 1,
            };
            (output, !json_output, exit_code)
        }
    }
}

/// 单次 IPC 连接尝试的结果。
#[derive(Debug)]
pub enum ConnectResult {
    /// 成功收到响应。
    Response(IpcResponseEnvelope),
    /// 连接守护进程套接字失败。
    ConnectError(String),
    /// 已连接但请求/响应期间失败。
    TransportError(String),
}

/// 尝试连接守护进程并发送请求。
pub async fn try_connect_and_send(path: &Path, request: &IpcRequestEnvelope) -> ConnectResult {
    match UnixSocketClient::connect(path).await {
        Ok(mut client) => match client.request(request).await {
            Ok(response) => ConnectResult::Response(response),
            Err(e) => ConnectResult::TransportError(format!("{e}")),
        },
        Err(e) => ConnectResult::ConnectError(format!("{e}")),
    }
}

/// 格式化连接/传输错误以供输出。
pub fn format_connection_error(err_msg: &str, json_output: bool) -> (String, bool) {
    if json_output {
        (
            serde_json::to_string(&json!({
                "error": { "code": "DAEMON_UNAVAILABLE", "message": err_msg }
            }))
            .unwrap(),
            false,
        )
    } else {
        (format!("Cannot connect to daemon: {err_msg}"), true)
    }
}

/// 格式化传输错误以供输出。
pub fn format_transport_error(err_msg: &str, json_output: bool) -> (String, bool) {
    if json_output {
        (
            serde_json::to_string(&json!({
                "error": { "code": "INTERNAL", "message": err_msg }
            }))
            .unwrap(),
            false,
        )
    } else {
        (format!("Error communicating with daemon: {err_msg}"), true)
    }
}

/// 把命令行字符串解析成 [`flick_domain::settings::SettingValue`]。
///
/// 支持三种写法：带类型标签的 JSON（`{"Enum":"light"}`）、JSON 字面量
/// （`true` / `42` / `"text"`），其余按普通字符串处理。
pub fn parse_setting_value(raw: &str) -> flick_domain::settings::SettingValue {
    use flick_domain::settings::SettingValue;
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<SettingValue>(trimmed) {
        return value;
    }
    match trimmed {
        "true" => return SettingValue::Bool(true),
        "false" => return SettingValue::Bool(false),
        _ => {}
    }
    if let Ok(integer) = trimmed.parse::<i64>() {
        return SettingValue::Integer(integer);
    }
    if let Ok(text) = serde_json::from_str::<String>(trimmed) {
        return SettingValue::String(text);
    }
    SettingValue::String(raw.to_string())
}

#[cfg(test)]
mod setting_value_tests {
    use super::parse_setting_value;
    use flick_domain::settings::SettingValue;

    #[test]
    fn parses_tagged_json() {
        assert_eq!(
            parse_setting_value(r#"{"Enum":"light"}"#),
            SettingValue::Enum("light".to_string())
        );
    }

    #[test]
    fn parses_literals_and_plain_text() {
        assert_eq!(parse_setting_value("true"), SettingValue::Bool(true));
        assert_eq!(parse_setting_value(" 42 "), SettingValue::Integer(42));
        assert_eq!(
            parse_setting_value("\"quoted\""),
            SettingValue::String("quoted".to_string())
        );
        assert_eq!(
            parse_setting_value("dark"),
            SettingValue::String("dark".to_string())
        );
    }
}
