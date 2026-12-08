//! 插件平台能力契约的导出与 trait object 调用测试。

use std::sync::{Arc, Mutex};

use flick_domain::PluginPlatform;

#[derive(Default)]
struct RecordingPlatform {
    events: Arc<Mutex<Vec<String>>>,
}

impl PluginPlatform for RecordingPlatform {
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
    let platform: Arc<dyn PluginPlatform> = Arc::new(RecordingPlatform {
        events: Arc::clone(&events),
    });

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
