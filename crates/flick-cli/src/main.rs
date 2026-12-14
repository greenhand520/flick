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
        /// 只取动作产出的数据，不弹窗口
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
        /// 只取动作产出的数据，不弹窗口。
        ///
        /// 缺省是完整调用：动作要开窗口时会把插件窗口显示出来，响应同时带
        /// `session_id`/`plugin_id`/`surface_id` 与动作数据。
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
    /// 不经守护进程，直接拉起插件进程并打开它的 Surface（调插件用）
    ///
    /// 走的是与守护进程相同的 IPC 协议，插件侧无需任何改动。适合开发插件时
    /// 断点调试：窗口仍由插件自己画，CLI 只负责握手与开窗。
    PluginOpen {
        /// 插件 id（须与插件 `Hello` 里自报的一致）
        plugin_id: String,
        /// 要打开的 Surface id
        surface: String,
        /// 参数，形如 `--param key=value`，可重复
        #[arg(long = "param", value_name = "KEY=VALUE")]
        param: Vec<String>,
        /// 插件可执行文件；缺省按安装约定找
        /// `<配置根>/plugins/sub_process/<plugin_id>/<plugin_id>`
        #[arg(long)]
        binary: Option<PathBuf>,
        /// 该 Surface 需要搜索框
        #[arg(long)]
        needs_search: bool,
        /// 该 Surface 显示底栏
        #[arg(long)]
        footer: bool,
        /// 开窗后挂在这里直到插件退出（缺省行为；窗口由插件自己画，
        /// CLI 一撤插件就被收掉，所以本来也只能等）
        #[arg(long)]
        wait: bool,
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
    data_only: bool,
) -> IpcCommand {
    let params = match flick_cli::parse_params(param) {
        Ok(params) => params,
        Err(message) => {
            eprintln!("Error: {message}");
            process::exit(1);
        }
    };
    match flick_cli::invoke_command(action, surface, plugin_id, text, &params, data_only) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("Error: {message}");
            process::exit(1);
        }
    }
}

/// 不经守护进程直接拉起插件并开窗；返回进程退出码。
#[allow(clippy::too_many_arguments)]
async fn run_plugin_open(
    plugin_id: String,
    surface: String,
    param: Vec<String>,
    binary: Option<PathBuf>,
    needs_search: bool,
    footer: bool,
    wait: bool,
) -> i32 {
    let params = match parse_params(&param) {
        Ok(params) => params.into_iter().collect(),
        Err(message) => {
            eprintln!("Error: {message}");
            return 1;
        }
    };
    // 两个根都按平台约定现算：用户在哪台机器上敲这条命令，就在哪台机器上找插件。
    let dirs = match flick_data::DataDirectories::discover() {
        Ok(dirs) => dirs,
        Err(error) => {
            eprintln!("Error: {error}");
            return 1;
        }
    };
    let command = binary.unwrap_or_else(|| flick_cli::direct::installed_binary(dirs.config_root(), &plugin_id));
    if !command.is_file() {
        eprintln!(
            "Error: 找不到插件可执行文件 {}；用 --binary 指定，或按约定安装到 {}",
            command.display(),
            flick_cli::direct::installed_root(dirs.config_root()).display()
        );
        return 1;
    }
    // 没有设置服务可用，用内建深色：调试时主题不是重点。
    let mut request = flick_cli::direct::DirectOpen::new(plugin_id.clone(), command, surface.clone());
    request.params = params;
    // `--needs-search` / `--footer` 只用来强制打开；不写就听插件自己的声明。
    request.needs_search = needs_search.then_some(true);
    request.footer = footer.then_some(true);
    let runtime_dir = dirs.runtime_root().to_path_buf();
    let report = match flick_cli::direct::open_directly(request, &runtime_dir).await {
        Ok(report) => report,
        Err(error) => {
            eprintln!("Error: {error}");
            return 1;
        }
    };
    println!(
        "已请求插件 {} 打开 Surface {}（会话 {}）",
        plugin_id, surface, report.session_id
    );
    if !report.surfaces.is_empty() {
        println!("插件自报的 Surface：{}", report.surfaces.join("、"));
    }
    if !wait {
        // 窗口是插件自己画的，CLI 一退出插件就被收掉、窗口跟着消失，
        // 所以「发完请求就撤」在这里等于什么都没发生——必须等。
        println!("窗口由插件自己画；保持本终端开着，按 Ctrl-C 结束。");
    }
    // 插件进程的句柄在 `report` 里：丢掉它窗口就没了，所以一路拿到最后。
    // 数据目录同样由工具定（`<配置根>/plugins/data`），插件只该知道「有地方存」。
    let store = flick_plugin_dev::store::JsonStore::shared(flick_plugin_dev::data_root(
        dirs.config_root(),
    ));
    let supervisor = &report.supervisor;
    flick_cli::direct::pump_until_closed(supervisor, Some(store), |message| {
        println!("{message:?}");
    })
    .await;
    println!("插件已退出或断开，结束。");
    0
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    // 直连插件这条命令根本不碰守护进程，先分流：否则一台没跑守护进程的机器
    // 连「自己拉起插件」都会被要求先启动守护进程。
    if let Command::PluginOpen {
        plugin_id,
        surface,
        param,
        binary,
        needs_search,
        footer,
        wait,
    } = cli.command
    {
        process::exit(run_plugin_open(plugin_id, surface, param, binary, needs_search, footer, wait).await);
    }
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
            data_only,
        } => invoke_command(Some(&action_id), None, None, &text, &[], data_only),
        Command::Invoke {
            action,
            surface,
            plugin_id,
            text,
            param,
            data_only,
        } => invoke_command(
            action.as_deref(),
            surface.as_deref(),
            plugin_id.as_deref(),
            &text,
            &param,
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
        // 上面已经分流走，不会到这里。
        Command::PluginOpen { .. } => unreachable!("plugin-open 不经过守护进程"),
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
