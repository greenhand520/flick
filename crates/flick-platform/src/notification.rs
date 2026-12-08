//! 桌面通知契约。

pub trait Notifier: Send + Sync {
    /// 发送一条正文通知；成功返回 true。
    fn notify(&self, body: &str) -> bool;
}
