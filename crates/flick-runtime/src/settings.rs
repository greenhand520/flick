//! 设置快照读取 —— 动作、能力与搜索 Provider 三侧共用的一份实现。
//!
//! 三侧都要「按插件 id 取设置快照」：动作调用喂给处理器上下文、能力调用喂给
//! 提供方上下文、搜索 Provider 执行喂给 `SearchProvider`。句柄类型与读取逻辑
//! 只留一份，避免各侧各写一遍。

use flick_domain::settings::ConfigSnapshot;
use flick_plugin::SettingsProvider;
use std::sync::Arc;

/// 设置快照提供者的共享句柄；`None` 表示设置系统不可用。
pub(crate) type SettingsHandle = Arc<std::sync::RwLock<Option<Arc<dyn SettingsProvider>>>>;

/// 解析某插件当前的设置快照；无 provider 时返回空快照。
pub(crate) fn snapshot_for(settings: &SettingsHandle, plugin_id: &str) -> ConfigSnapshot {
    match settings.read().unwrap().as_ref() {
        Some(provider) => provider.snapshot(plugin_id),
        None => ConfigSnapshot::empty(),
    }
}
