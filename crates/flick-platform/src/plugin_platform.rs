//! 把宿主注入的宿主信息快照与通知器包装成插件可见的平台能力门面。

use std::sync::Arc;

use flick_domain::{HostInfo, PluginPlatform};

use crate::notification::Notifier;

/// 把宿主注入的宿主信息快照与通知器包装成插件可见的平台能力门面。
pub struct PluginPlatformFacade {
    /// 启动时采集的宿主信息快照；`host_info()` 返回同一份 `Arc`。
    host_info: Arc<HostInfo>,
    /// 宿主通知器；`notify` 直接委托给它。
    notifier: Arc<dyn Notifier>,
}

impl PluginPlatformFacade {
    /// 用宿主信息快照与通知器构造门面。
    pub fn new(host_info: Arc<HostInfo>, notifier: Arc<dyn Notifier>) -> Self {
        Self {
            host_info,
            notifier,
        }
    }
}

impl PluginPlatform for PluginPlatformFacade {
    /// 返回启动期注入的宿主信息快照；不重新采集。
    fn host_info(&self) -> Arc<HostInfo> {
        Arc::clone(&self.host_info)
    }

    /// 委托宿主通知器发送正文通知。
    fn notify(&self, body: &str) -> bool {
        self.notifier.notify(body)
    }

    /// 用系统默认程序打开 URL；协议白名单在 `url::open_url` 中校验。
    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::url::open_url(url)
    }
}
