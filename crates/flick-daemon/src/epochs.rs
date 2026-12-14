//! 进程外插件的启动秩序：代号与拉起。
//!
//! 这两样单独成模块，是为了让 `plugin_windows` 不依赖 `bootstrap` 的全部
//! 重量——测试把 `plugin_windows` 当模块拉进来时，跟着它一起编的只有这里。

use std::path::Path;

use flick_plugin_ipc::{PluginSupervisor, SpawnReason};

/// 这次守护进程运行期间发出的 epoch 序号。
///
/// 从 1 开始递增，每拉起一个新插件进程取一个。它的作用是让「同一个插件的第
/// 二份进程」和「第一份」区分得开：插件自己看不出这件事（新进程内存是空的），
/// 宿主的回话路由也靠它把迟到的答案对的丢掉，而不是塞进新进程的槽位。
pub struct EpochCounter(std::sync::atomic::AtomicU64);

impl EpochCounter {
    pub fn new() -> Self {
        Self(std::sync::atomic::AtomicU64::new(0))
    }

    /// 取下一个 epoch（从 1 开始）。
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
}

impl Default for EpochCounter {
    fn default() -> Self {
        Self::new()
    }
}

/// 拉起一个进程外插件，等它握手完成。
///
/// 启动时的 Eager 循环与「用户第一次用到它」都走这里：两处要做的检查一样
/// （可执行文件在不在、socket 目录建没建），分开写迟早会漂。
pub async fn spawn_sub_process(
    dirs: &flick_data::DataDirectories,
    runtime_dir: &Path,
    plugin_id: &str,
    epoch: u64,
    reason: SpawnReason,
) -> Result<PluginSupervisor, String> {
    // 安装位置由目录名决定：`plugins/sub_process/<plugin_id>/<plugin_id>`。
    let binary = dirs
        .config_root()
        .join("plugins")
        .join("sub_process")
        .join(plugin_id)
        .join(plugin_id);
    if !binary.is_file() {
        return Err(format!("插件可执行文件不存在：{}", binary.display()));
    }
    let spec = flick_plugin_ipc::SpawnSpec {
        plugin_id: plugin_id.to_string(),
        command: binary,
        args: Vec::new(),
        env: Vec::new(),
        epoch,
        reason,
    };
    PluginSupervisor::spawn(spec, runtime_dir)
        .await
        .map_err(|error| format!("拉起失败：{error}"))
}
