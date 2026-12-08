//! 插件平台能力契约的导出与 trait object 调用测试。

use std::sync::{Arc, Mutex};

use flick_domain::{HostInfo, PluginPlatform};

#[derive(Default)]
struct RecordingPlatform {
    events: Arc<Mutex<Vec<String>>>,
    host_info: Arc<HostInfo>,
}

impl PluginPlatform for RecordingPlatform {
    fn host_info(&self) -> Arc<HostInfo> {
        Arc::clone(&self.host_info)
    }

    fn notify(&self, body: &str) -> bool {
        self.events
            .lock()
            .unwrap()
            .push(format!("notify:{body}"));
        true
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("open:{url}"));
        Ok(())
    }
}

#[test]
fn plugin_platform_contract_is_callable_through_trait_object() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let host_info = Arc::new(HostInfo {
        kernel: "test-kernel".to_string(),
        ..HostInfo::default()
    });
    let platform: Arc<dyn PluginPlatform> = Arc::new(RecordingPlatform {
        events: Arc::clone(&events),
        host_info: Arc::clone(&host_info),
    });

    assert!(Arc::ptr_eq(&platform.host_info(), &host_info));
    assert!(platform.notify("done"));
    platform.open_url("https://example.com").unwrap();

    assert_eq!(
        *events.lock().unwrap(),
        vec![
            "notify:done".to_string(),
            "open:https://example.com".to_string(),
        ]
    );
}
