//! 平台实现组装点；新增操作系统只需在此添加 cfg 分支。

use flick_platform::Platform;
use flick_platform::shortcut::IntentSink;
use std::sync::Arc;

/// 延迟绑定真实 IntentSink：组装点在 main 创建，而真实 sink 只有在
/// background runtime 里拿到 `intent_tx` 和 `hotkeys` 后才能构造。
pub struct DeferredIntentSink {
    inner: std::sync::OnceLock<Arc<dyn IntentSink>>,
}

impl DeferredIntentSink {
    pub fn new() -> Self {
        Self {
            inner: std::sync::OnceLock::new(),
        }
    }

    pub fn set(&self, sink: Arc<dyn IntentSink>) {
        let _ = self.inner.set(sink);
    }
}

impl IntentSink for DeferredIntentSink {
    fn send_intent(&self, intent: flick_domain::UiIntent) {
        if let Some(inner) = self.inner.get() {
            inner.send_intent(intent);
        }
    }

    fn activate_shortcut(&self, shortcut_id: &str) {
        if let Some(inner) = self.inner.get() {
            inner.activate_shortcut(shortcut_id);
        }
    }
}

/// 构造当前平台的能力集合。
pub fn platform(intents: Arc<dyn IntentSink>) -> Arc<Platform> {
    #[cfg(target_os = "linux")]
    {
        use flick_adapters_linux::{
            AshpdPortalClient, LinuxGpuSelector, LinuxHostInfo, LinuxNotifier, LinuxScreen,
            LinuxSessionProbe, LinuxTray,
        };
        use flick_platform::shortcut::ShortcutAdapter;

        Arc::new(Platform {
            shortcuts: Arc::new(ShortcutAdapter::new_with_client(
                intents,
                Arc::new(AshpdPortalClient::new()),
            )),
            screen: Arc::new(LinuxScreen),
            tray: Arc::new(LinuxTray),
            notifier: Arc::new(LinuxNotifier),
            host_info: Arc::new(LinuxHostInfo),
            session: Arc::new(LinuxSessionProbe),
            gpu: Arc::new(LinuxGpuSelector),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = intents;
        compile_error!("flick-daemon: 缺少当前平台的 adapter 实现")
    }
}
