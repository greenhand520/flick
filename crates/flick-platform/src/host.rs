//! 主机信息采集契约。

pub trait HostInfoCollector: Send + Sync {
    fn collect_host_info(&self) -> flick_domain::HostInfo;
}
