//! 插件可调用的平台能力契约；实现由宿主注入，domain 不含 OS 依赖。

use std::sync::Arc;

use crate::host::HostInfo;

/// 插件可调用的平台能力契约；实现由宿主注入，domain 不含 OS 依赖。
pub trait PluginPlatform: Send + Sync {
    /// 读取启动时采集的宿主信息快照；插件按需调用，不再由上下文直接携带。
    fn host_info(&self) -> Arc<HostInfo>;

    /// 发送一条正文通知；成功返回 true。
    fn notify(&self, body: &str) -> bool;

    /// 用系统默认程序打开 URL；仅允许 http/https/mailto。
    fn open_url(&self, url: &str) -> Result<(), String>;
}
