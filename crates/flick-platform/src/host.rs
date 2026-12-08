//! 主机信息采集契约。

pub trait HostInfoCollector: Send + Sync {
    fn collect_host_info(&self) -> flick_domain::HostInfo;
}

/// 未注入实现时的 no-op 实现。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHostInfoCollector;

impl HostInfoCollector for NoopHostInfoCollector {
    fn collect_host_info(&self) -> flick_domain::HostInfo {
        flick_domain::HostInfo::default()
    }
}
