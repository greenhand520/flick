//! 不经守护进程直接驱动一个插件进程。
//!
//! 平时插件由守护进程拉起、由守护进程代传 `OpenWindow`。调插件时这个便利会
//! 挡路：想验证一个插件在改、守护进程却还挂着上一版的二进制。这里给出另一条
//! 路——CLI 自己 bind 一条 socket、自己拉起插件、自己发 `OpenWindow`，整条
//! 握手与开窗协议和守护进程走的是**同一份** [`flick_plugin_ipc`]，所以插件
//! 侧一句代码都不用改。
//!
//! 与守护进程的差别只有两点，都是刻意的：
//!
//! 1. **谁开窗口**：宿主说「开」，窗口仍由插件进程自己开；CLI 只负责把请求
//!    送到，并等它回一句「开出来了」。
//! 2. **窗口挡在前台时 CLI 才看得出效果**：CLI 不画任何窗口，关掉它时插件进程
//!    会被一起收掉（`kill_on_drop`），所以调试时别急着按 Ctrl-C。

use std::path::{Path, PathBuf};

use flick_domain::SurfaceSessionId;
use flick_plugin_ipc::{HostMessage, PluginMessage, PluginSupervisor, SpawnSpec, WireError};

/// 一次「不开守护进程、直接开插件窗口」的请求。
#[derive(Debug, Clone)]
pub struct DirectOpen {
    /// 插件 id，必须与插件 `Hello` 里自报的一致。
    pub plugin_id: String,
    /// 插件可执行文件。
    pub command: PathBuf,
    /// 要打开的 Surface id。
    pub surface_id: String,
    /// Surface 参数。
    pub params: std::collections::BTreeMap<String, String>,
    /// 是否需要搜索框。
    pub needs_search: bool,
    /// 是否显示底栏。
    pub footer: bool,
    /// 当前主题。
    pub theme: flick_domain::theme::ThemeSnapshot,
    /// 窗口控制按钮风格。
    pub window_controls: flick_domain::WindowControlStyle,
}

/// 一次直接开窗的结果。
///
/// 手上这份 `supervisor` 就是插件进程的句柄：**丢了它插件就被收掉**
/// （`kill_on_drop`），窗口也跟着没了。调用方必须一直拿着，直到用户结束。
pub struct DirectOpenReport {
    /// 本次分配的窗口会话 id。
    pub session_id: SurfaceSessionId,
    /// 插件在 `Hello` 里自报的全部 Surface id。
    pub surfaces: Vec<String>,
    /// 活着的插件进程。
    pub supervisor: PluginSupervisor,
}

/// 直接用一份现成的 `SpawnSpec` 开窗。
///
/// `runtime_dir` 下会临时建 `<runtime_dir>/plugins/<plugin_id>.sock`，用完由
/// [`PluginSupervisor`] 的 `Drop` 清掉——和守护进程的运行期目录约定一致。
pub async fn open_directly(
    request: DirectOpen,
    runtime_dir: &Path,
) -> Result<DirectOpenReport, WireError> {
    let spec = SpawnSpec {
        plugin_id: request.plugin_id.clone(),
        command: request.command,
        args: Vec::new(),
        env: Vec::new(),
    };
    let supervisor = PluginSupervisor::spawn(spec, runtime_dir).await?;
    let surfaces = supervisor
        .surfaces()
        .iter()
        .map(|(surface_id, _)| surface_id.clone())
        .collect::<Vec<_>>();
    let session_id = SurfaceSessionId::new();
    // 样式由主题推出来，先算再搬主题。
    let style = flick_plugin_protocol::SurfaceStyle::from_theme(&request.theme);
    let message = HostMessage::OpenWindow {
        session_id,
        needs_search: request.needs_search,
        surface: request.surface_id.clone(),
        params: request.params,
        theme: request.theme,
        style,
        window_controls: request.window_controls,
        footer: request.footer,
    };
    match supervisor.open_window(message).await? {
        flick_plugin_ipc::PluginWindowReply::Opened => {}
        flick_plugin_ipc::PluginWindowReply::Failed(reason) => {
            return Err(WireError::Rejected(format!(
                "插件 {} 没打开窗口：{reason}",
                request.plugin_id
            )));
        }
        flick_plugin_ipc::PluginWindowReply::Disconnected => {
            return Err(WireError::Rejected(format!(
                "插件 {} 的进程已经不在了",
                request.plugin_id
            )));
        }
    }
    // 插件自报的清单里没有这个 id：说明它连自己有什么 Surface 都没说清，
    // 窗口开出来了也多半是别的页面，早点告诉用户比让人对着一个空窗猜好。
    if !surfaces.iter().any(|id| id == &request.surface_id) {
        // CLI 不引 tracing：命令行工具的话该直接被人看见。
        eprintln!(
            "警告：插件 {} 开出了窗口，但 Hello 里没有声明 Surface {}（自报：{:?}）",
            request.plugin_id, request.surface_id, surfaces
        );
    }
    Ok(DirectOpenReport {
        session_id,
        surfaces,
        supervisor,
    })
}

/// 等到插件进程结束（用户关窗后插件进程可能自己退出，也可能一直留着）。
///
/// 读帧循环跑在这里：一边等插件说话，一边把它的消息打到 stderr，直到连接断开。
/// 返回是否正常结束。
pub async fn pump_until_closed(supervisor: &PluginSupervisor, mut on_message: impl FnMut(&PluginMessage)) {
    loop {
        match supervisor.recv().await {
            Ok(message) => on_message(&message),
            Err(error) => {
                // 连接断了就是插件没了；这不是 CLI 的错，安静收摊即可。
                let _ = error;
                return;
            }
        }
    }
}

/// 插件安装目录下的可执行文件：`<config>/plugins/sub_process/<plugin_id>/<plugin_id>`。
///
/// 与守护进程的 [`crate::sub_process_dir`] 约定一致；CLI 单独成 crate，拿不到
/// 那边的 `bootstrap`，所以在这里按同一套规则重算一遍。
pub fn installed_binary(config_root: &Path, plugin_id: &str) -> PathBuf {
    config_root
        .join("plugins")
        .join("sub_process")
        .join(plugin_id)
        .join(plugin_id)
}

/// 进程外插件目录的约定：`<config>/plugins/sub_process`。
pub fn installed_root(config_root: &Path) -> PathBuf {
    config_root.join("plugins").join("sub_process")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_path_follows_the_install_convention() {
        assert_eq!(
            installed_binary(Path::new("/cfg"), "flick.builtin.symbol.emoji"),
            PathBuf::from("/cfg/plugins/sub_process/flick.builtin.symbol.emoji/flick.builtin.symbol.emoji")
        );
        assert_eq!(
            installed_root(Path::new("/cfg")),
            PathBuf::from("/cfg/plugins/sub_process")
        );
    }
}
