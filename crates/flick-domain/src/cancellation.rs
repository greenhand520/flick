//! 协作式取消句柄（领域层抽象）。
//!
//! 领域层只描述「可被取消」这一能力，不绑定具体异步运行时；真实实现由
//! 宿主（`flick-runtime`）用 tokio 的取消令牌提供，从而避免
//! `flick-domain` 及其下游（如 `flick-plugin`）被迫依赖 tokio。

use std::sync::Arc;

/// 协作式取消句柄：插件上下文用它感知宿主的取消请求。
#[async_trait::async_trait]
pub trait Cancellation: Send + Sync {
    /// 请求取消。
    fn cancel(&self);

    /// 是否已被取消。
    fn is_cancelled(&self) -> bool;

    /// 等待取消发生；已取消时立即返回。
    async fn cancelled(&self);
}

/// 永不被取消的空实现，供测试或无需取消的调用方使用。
#[derive(Debug, Default, Clone, Copy)]
pub struct Uncancelable;

#[async_trait::async_trait]
impl Cancellation for Uncancelable {
    fn cancel(&self) {}

    fn is_cancelled(&self) -> bool {
        false
    }

    async fn cancelled(&self) {
        // 永不就绪：需要一个永久的 pending future。
        std::future::pending::<()>().await
    }
}

/// 便捷构造一个空取消句柄。
pub fn uncancelable() -> Arc<dyn Cancellation> {
    Arc::new(Uncancelable)
}
