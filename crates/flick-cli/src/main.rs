use clap::{Parser, Subcommand};
use flick_cli::*;
use flick_ipc::message::*;
use std::path::PathBuf;
use std::process;

#[derive(Parser)]
#[command(
    name = "flick",
    about = "Flick launcher control",
    long_about = "Control the Flick daemon. The 'toggle' command is intended as an IPC fallback for desktop environment custom shortcut binding."
)]
struct Cli {
    /// 守护进程套接字路径（默认：$XDG_RUNTIME_DIR/flick/flick.sock）
    #[arg(long)]
    socket: Option<PathBuf>,

    /// 输出 JSON 而非人类可读文本
    #[arg(long)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 切换搜索面板的可见性（桌面快捷键绑定的 IPC 回退方案）
    Toggle,
    /// 按标识符触发特定动作（invoke 的兼容别名）
    Trigger {
        /// 要调用的动作标识符
        action_id: String,
        /// 动作的文本输入
        #[arg(long, default_value = "")]
        text: String,
        /// 动作打开 Surface 时是否显示窗口
        #[arg(long)]
        window: bool,
        /// 只取动作产出的数据，不打开窗口
        #[arg(long)]
        data_only: bool,
    },
    /// 执行一次统一调用（协议 v6：携带 InvocationTarget）
    Invoke {
        /// 要调用的动作标识符（与 --surface 二选一）
        #[arg(long, conflicts_with = "surface")]
        action: Option<String>,
        /// 要打开的 Surface 标识符（需要 --plugin-id）
        #[arg(long, requires = "plugin_id")]
        surface: Option<String>,
        /// Surface 所属插件 id
        #[arg(long)]
        plugin_id: Option<String>,
        /// 动作的文本输入
        #[arg(long, default_value = "")]
        text: String,
        /// 参数，形如 `--param key=value`，可重复。
        ///
        /// 对 Action 是动作 `input_schema` 声明的字段值；对 Surface 是插件参数。
        #[arg(long = "param", value_name = "KEY=VALUE")]
        param: Vec<String>,
        /// Surface 打开后显示窗口（默认只回传结果，不动 UI）
        #[arg(long)]
        window: bool,
        /// 只取动作产出的数据，不打开窗口（与 --window 同时给时以 --window 为准）
        #[arg(long, conflicts_with = "surface")]
        data_only: bool,
    },
    /// 搜索动作与插件（默认表格，--json 输出结构化结果）
    Search {
        /// 查询文本
        query: String,
    },
    /// 显示守护进程状态
    Status,
    /// 显示有关会话和 Portal 的诊断信息
    Doctor,
    /// 快捷键管理
    Shortcuts {
        #[command(subcommand)]
        action: ShortcutsAction,
    },
    /// 正常关闭守护进程
    Shutdown,
    /// 管理全局快捷键绑定
    Hotkeys {
        #[command(subcommand)]
        action: HotkeysAction,
    },
    /// 显示搜索面板（绕过 Portal 快捷键）
    Show,
    /// 隐藏搜索面板
    Hide,
    /// 设置管理（列出/读取/写入/重置）
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
}

#[derive(Subcommand)]
enum HotkeysAction {
    /// 列出全部绑定
    List,
    /// 新增或覆盖一条绑定
    Set {
        /// 绑定 id（缺省由宿主生成）
        #[arg(long)]
        id: Option<String>,
        /// 快捷键，如 `Ctrl+Alt+D`
        #[arg(long)]
        shortcut: String,
        /// 目标是 Action
        #[arg(long)]
        action: Option<String>,
        /// 目标是 Surface
        #[arg(long)]
        surface: Option<String>,
        /// Surface 所属插件 id（与 --surface 搭配使用）
        #[arg(long)]
        plugin_id: Option<String>,
        /// Action 的文本输入
        #[arg(long, default_value = "")]
        text: String,
        /// 展示标签
        #[arg(long, default_value = "")]
        label: String,
    },
    /// 删除一条绑定
    Remove {
        /// 绑定 id
        id: String,
    },
}

#[derive(Subcommand)]
enum SettingsAction {
    /// 列出某个命名空间下的已设置值
    List {
        /// 命名空间：`core` 或插件 id（如 flick.builtin.apps）
        namespace: String,
    },
    /// 读取单个设置项
    Get {
        /// 全限定键，如 `core.theme.mode`
        key: String,
    },
    /// 写入单个设置项
    Set {
        /// 全限定键，如 `core.theme.mode`
        key: String,
        /// 值：JSON 字面量（true / 42 / "text" / {"Enum":"light"}），
        /// 解析失败时按字符串处理
        value: String,
    },
    /// 重置单个设置项
    ResetKey {
        /// 全限定键
        key: String,
    },
    /// 重置整个命名空间的值（保留声明）
    ResetNamespace {
        /// 命名空间
        namespace: String,
    },
}

#[derive(Subcommand)]
enum ShortcutsAction {
    /// 通过 Portal 配置搜索快捷键（打开 Portal 绑定界面）。
    /// 默认首选触发器：Alt+Space（设置系统 `core.shortcut.toggle_search` 是唯一真相）。
    Configure {
        /// toggle-search 的首选按键触发器（例如 "Alt+Space"、"Ctrl+Space"）
        #[arg(long = "toggle-search", alias = "show-search", default_value = "Alt+Space")]
        preferred_trigger: String,
    },
    /// 重新连接到 Portal 会话（仅用于恢复，无绑定界面）
    Reconnect,
}

/// 渲染结果：搜索命令额外支持表格输出。
fn render_result(
    result: &IpcResult,
    json_output: bool,
    search_table: bool,
) -> (String, bool, i32) {
    if search_table {
        if let IpcResult::Ok(value) = result {
            return (flick_cli::format_search_table(value), false, 0);
        }
    }
    format_result(result, json_output)
}

/// 解析 `--param` 并构造 `Invoke`；`--param` 非法时以非零码退出。
fn invoke_command(
    action: Option<&str>,
    surface: Option<&str>,
    plugin_id: Option<&str>,
    text: &str,
    param: &[String],
    window: bool,
    data_only: bool,
) -> IpcCommand {
    let params = match flick_cli::parse_params(param) {
        Ok(params) => params,
        Err(message) => {
            eprintln!("Error: {message}");
            process::exit(1);
        }
    };
    match flick_cli::invoke_command(action, surface, plugin_id, text, &params, window, data_only) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("Error: {message}");
            process::exit(1);
        }
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let path = match cli.socket {
        Some(path) => path,
        None => match default_socket_path() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Error: {error}");
                process::exit(2);
            }
        },
    };
    let json_output = cli.json;
    // 搜索命令默认输出人读表格；`--json` 时仍输出 JSON。
    let search_table = matches!(&cli.command, Command::Search { .. }) && !json_output;

    let command = match cli.command {
        Command::Toggle => IpcCommand::Toggle,
        Command::Trigger {
            action_id,
            text,
            window,
            data_only,
        } => invoke_command(Some(&action_id), None, None, &text, &[], window, data_only),
        Command::Invoke {
            action,
            surface,
            plugin_id,
            text,
            param,
            window,
            data_only,
        } => invoke_command(
            action.as_deref(),
            surface.as_deref(),
            plugin_id.as_deref(),
            &text,
            &param,
            window,
            data_only,
        ),
        Command::Search { query } => IpcCommand::Search { query },
        Command::Status => IpcCommand::Status,
        Command::Doctor => IpcCommand::Doctor,
        Command::Shortcuts { action } => match action {
            ShortcutsAction::Configure { preferred_trigger } => {
                IpcCommand::ShortcutsConfigure { preferred_trigger }
            }
            ShortcutsAction::Reconnect => IpcCommand::ShortcutsReconnect,
        },
        Command::Shutdown => IpcCommand::Shutdown,
        Command::Show => IpcCommand::Show,
        Command::Hide => IpcCommand::Hide,
        Command::Hotkeys { action } => match action {
            HotkeysAction::List => IpcCommand::HotkeysList,
            HotkeysAction::Set {
                id,
                shortcut,
                action,
                surface,
                plugin_id,
                text,
                label,
            } => match hotkey_target(
                action.as_deref(),
                surface.as_deref(),
                plugin_id.as_deref(),
                &text,
            ) {
                Ok(target) => IpcCommand::HotkeySet {
                    id,
                    shortcut,
                    target,
                    label,
                },
                Err(message) => {
                    eprintln!("Error: {message}");
                    process::exit(1);
                }
            },
            HotkeysAction::Remove { id } => IpcCommand::HotkeyRemove { id },
        },
        Command::Settings { action } => match action {
            SettingsAction::List { namespace } => IpcCommand::SettingsList { namespace },
            SettingsAction::Get { key } => IpcCommand::SettingsGet { key },
            SettingsAction::Set { key, value } => IpcCommand::SettingsSet {
                key,
                value: parse_setting_value(&value),
            },
            SettingsAction::ResetKey { key } => IpcCommand::SettingsReset {
                key: Some(key),
                namespace: None,
            },
            SettingsAction::ResetNamespace { namespace } => IpcCommand::SettingsReset {
                key: None,
                namespace: Some(namespace),
            },
        },
    };

    let request = build_request(command);

    // 首次尝试
    let exit_code = match try_connect_and_send(&path, &request).await {
        ConnectResult::Response(response) => {
            let (output, is_stderr, code) = render_result(&response.result, json_output, search_table);
            if is_stderr {
                eprintln!("{output}");
            } else {
                println!("{output}");
            }
            code
        }
        ConnectResult::ConnectError(_e) => {
            2 // 将在下方处理以进行 toggle 重试
        }
        ConnectResult::TransportError(e) => {
            let (output, is_stderr) = format_transport_error(&e, json_output);
            if is_stderr {
                eprintln!("{output}");
            } else {
                println!("{output}");
            }
            1
        }
    };

    // 如果 Toggle 时守护进程不可用，尝试启动一次服务
    if exit_code == 2 {
        if matches!(request.command, IpcCommand::Toggle) {
            if !json_output {
                eprintln!("Daemon not running, attempting to start flick.service...");
            }
            let _ = tokio::process::Command::new("systemctl")
                .args(["--user", "start", "flick.service"])
                .output()
                .await;

            tokio::time::sleep(std::time::Duration::from_millis(500)).await;

            // 重试一次
            let retry_code = match try_connect_and_send(&path, &request).await {
                ConnectResult::Response(response) => {
                    let (output, is_stderr, code) = render_result(&response.result, json_output, search_table);
                    if is_stderr {
                        eprintln!("{output}");
                    } else {
                        println!("{output}");
                    }
                    code
                }
                ConnectResult::ConnectError(_e) => {
                    let (output, is_stderr) = format_connection_error(&_e, json_output);
                    if is_stderr {
                        eprintln!("{output}");
                    } else {
                        println!("{output}");
                    }
                    2
                }
                ConnectResult::TransportError(e) => {
                    let (output, is_stderr) = format_transport_error(&e, json_output);
                    if is_stderr {
                        eprintln!("{output}");
                    } else {
                        println!("{output}");
                    }
                    1
                }
            };
            process::exit(retry_code);
        }

        // 非 Toggle：打印连接错误
        let (output, is_stderr) = format_connection_error("daemon not reachable", json_output);
        if is_stderr {
            eprintln!("{output}");
        } else {
            println!("{output}");
        }
    }

    process::exit(exit_code);
}
