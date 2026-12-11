//! 把宿主注入的宿主信息快照与通知器包装成插件可见的平台能力门面。

use std::sync::Arc;

use flick_domain::{HostInfo, PluginPlatform};

use crate::notification::Notifier;
use crate::url::{SystemUrlOpener, UrlOpener};

/// 把宿主注入的宿主信息快照、通知器与链接打开器包装成插件可见的平台能力门面。
pub struct PluginPlatformFacade {
    /// 启动时采集的宿主信息快照；`host_info()` 返回同一份 `Arc`。
    host_info: Arc<HostInfo>,
    /// 宿主通知器；`notify` 直接委托给它。
    notifier: Arc<dyn Notifier>,
    /// 链接打开器；测试里换成记录型实现，避免真的拉起浏览器。
    url_opener: Arc<dyn UrlOpener>,
}

impl PluginPlatformFacade {
    /// 用宿主信息快照与通知器构造门面，链接交给系统默认浏览器。
    pub fn new(host_info: Arc<HostInfo>, notifier: Arc<dyn Notifier>) -> Self {
        Self::with_url_opener(host_info, notifier, Arc::new(SystemUrlOpener))
    }

    /// 与 [`Self::new`] 相同，但可指定链接打开器。
    pub fn with_url_opener(
        host_info: Arc<HostInfo>,
        notifier: Arc<dyn Notifier>,
        url_opener: Arc<dyn UrlOpener>,
    ) -> Self {
        Self {
            host_info,
            notifier,
            url_opener,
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

    /// 交给注入的链接打开器；协议白名单在 `url::open_url_with` 中统一校验。
    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::url::open_url_with(self.url_opener.as_ref(), url)
    }
}
