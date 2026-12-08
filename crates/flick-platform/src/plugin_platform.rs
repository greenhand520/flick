//! 把宿主注入的通知器包装成插件可见的平台能力门面。

use std::sync::Arc;

use flick_domain::PluginPlatform;

use crate::notification::Notifier;

/// 把宿主注入的通知器包装成插件可见的平台能力门面。
pub struct PluginPlatformFacade {
    /// 宿主通知器；`notify` 直接委托给它。
    notifier: Arc<dyn Notifier>,
}

impl PluginPlatformFacade {
    /// 用宿主通知器构造门面。
    pub fn new(notifier: Arc<dyn Notifier>) -> Self {
        Self { notifier }
    }
}

impl PluginPlatform for PluginPlatformFacade {
    /// 委托宿主通知器发送正文通知。
    fn notify(&self, body: &str) -> bool {
        self.notifier.notify(body)
    }

    /// 用系统默认程序打开 URL；协议白名单在 `url::open_url` 中校验。
    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::url::open_url(url)
    }
}
