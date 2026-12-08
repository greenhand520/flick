//! 平台门面把通知与 URL 能力委托给宿主实现的测试。

use std::sync::{Arc, Mutex};

use flick_domain::HostInfo;
use flick_platform::{NoopNotifier, PluginPlatform, PluginPlatformFacade};

#[derive(Default)]
struct RecordingNotifier {
    seen: Arc<Mutex<Vec<String>>>,
}

impl flick_platform::Notifier for RecordingNotifier {
    fn notify(&self, body: &str) -> bool {
        self.seen.lock().unwrap().push(body.to_string());
        true
    }
}

#[test]
fn facade_delegates_notify_to_host_notifier() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let notifier = Arc::new(RecordingNotifier {
        seen: Arc::clone(&seen),
    });
    let host_info = Arc::new(HostInfo::default());
    let facade = PluginPlatformFacade::new(Arc::clone(&host_info), notifier);

    assert!(Arc::ptr_eq(&facade.host_info(), &host_info));
    assert!(facade.notify("task done"));
    assert_eq!(*seen.lock().unwrap(), vec!["task done".to_string()]);
}

#[test]
fn facade_rejects_unknown_url_scheme() {
    let host_info = Arc::new(HostInfo::default());
    let facade = PluginPlatformFacade::new(host_info, Arc::new(NoopNotifier));

    let error = facade.open_url("file:///etc/passwd").unwrap_err();
    assert!(error.contains("不支持的链接协议"), "{error}");
}
