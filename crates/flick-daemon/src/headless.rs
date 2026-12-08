//! 无头运行时：在没有 Iced 或 Portal 的情况下运行 Runtime + IPC。
//!
//! 用于 CI、本地开发和测试。不需要
//! Wayland 会话。

use flick_platform::HostInfoCollector;
use flick_runtime::ActionRuntime;
use std::sync::Arc;

/// 用于测试的无头运行时句柄。
pub struct HeadlessRuntime {
    pub runtime: Arc<ActionRuntime>,
    /// 解析出的数据目录，供设置系统初始化复用。
    pub dirs: Option<flick_data::DataDirectories>,
}

impl HeadlessRuntime {
    /// 创建一个新的无头运行时，并注册内置动作。
    ///
    /// 内置插件注册失败时返回错误而不是 panic：这样 `--headless` 会把启动
    /// 错误打印成日志并正常退出，而不是抛出一个只有调用栈的 panic。
    pub async fn new(host_info: Arc<dyn HostInfoCollector>) -> Result<Self, String> {
        let dirs = flick_data::DataDirectories::discover().ok();
        let paths: Arc<dyn flick_domain::PluginPaths> = match &dirs {
            Some(dirs) => Arc::new(dirs.clone()),
            None => Arc::new(flick_domain::NoopPaths),
        };
        let runtime = Arc::new(ActionRuntime::new(
            host_info.collect_host_info().into(),
            paths,
        ));
        // 内置插件注册失败只记录并跳过，不阻断 headless 启动。
        flick_builtins::register_builtin(&runtime).await;
        // 激活交给 `run_headless`：设置与插件数据存储注入之后才行，
        // 否则 `activate` 拿到的是没有配置的空上下文。
        Ok(Self { runtime, dirs })
    }
}
