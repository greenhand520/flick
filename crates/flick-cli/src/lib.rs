//! `flick-cli` 库：可测试的 CLI 逻辑。
//!
//! 将参数解析、IPC 通信和输出格式化
//! 与 `main()` 入口点分离，以便各自独立测试。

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

/// 构造一个 Action 目标的 `Invoke` 命令（协议 v6）。
///
/// 标识符非法时返回可读错误，由调用方决定退出码。
pub fn action_invocation(action_id: &str, text: &str) -> Result<IpcCommand, String> {
    let id = flick_domain::ActionId::new(action_id).map_err(|error| error.user_message())?;
    Ok(IpcCommand::Invoke {
        target: flick_domain::InvocationTarget::action_with_input(
            id,
            flick_domain::ActionInput::plain_text(text),
        ),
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
    match (action, surface) {
        (Some(action), None) => {
            let id = flick_domain::ActionId::new(action).map_err(|error| error.user_message())?;
            Ok(flick_domain::InvocationTarget::action_with_input(
                id,
                flick_domain::ActionInput::plain_text(text),
            ))
        }
        (None, Some(surface)) => match plugin_id {
            Some(plugin_id) => Ok(flick_domain::InvocationTarget::surface(plugin_id, surface)),
            None => Err("--plugin-id is required when --surface is given".into()),
        },
        _ => Err("exactly one of --action or --surface is required".into()),
    }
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
