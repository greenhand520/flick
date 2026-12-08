//! 插件可调用的平台能力契约；实现由宿主注入，domain 不含 OS 依赖。

/// 插件可调用的平台能力契约；实现由宿主注入，domain 不含 OS 依赖。
pub trait PluginPlatform: Send + Sync {
    /// 发送一条正文通知；成功返回 true。
    fn notify(&self, body: &str) -> bool;

    /// 用系统默认程序打开 URL；仅允许 http/https/mailto。
    fn open_url(&self, url: &str) -> Result<(), String>;
}
