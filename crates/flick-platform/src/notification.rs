//! 桌面通知契约。

pub trait Notifier: Send + Sync {
    /// 发送一条正文通知；成功返回 true。
    fn notify(&self, body: &str) -> bool;
}

/// 测试与无桌面环境使用的空实现。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn notify(&self, _body: &str) -> bool {
        false
    }
}
