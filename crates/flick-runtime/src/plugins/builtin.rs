//! 进程内插件的注册 —— `BuiltInRust` 形态。
//!
//! 进程内插件的动作在宿主进程里执行：注册时把 [`Plugin::actions`]
//! 交出的处理器直接写进注册表，调用零转发。动态搜索来源与能力同样由
//! 插件自己声明（[`Plugin::search_providers`] / [`Plugin::capabilities`]），
//! 注册时一并收编；进程外插件的注册在 [`super::sub_process`]。

use flick_plugin::{Plugin, PluginRegistrationError};

use crate::registry::ActionRegistry;
use crate::runtime::ActionRuntime;

impl ActionRuntime {
    /// 注册一个进程内插件，一并收编它自带的动态搜索来源与能力。
    pub async fn register_plugin(&self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        self.register_and_record(&manifest, |registry| registry.register_plugin(plugin))
            .await
    }
}

impl ActionRegistry {
    /// 注册内置插件：统一标记为 `BuiltInRust`。
    pub fn register_plugin(&mut self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_kind(plugin, flick_domain::PluginKind::BuiltInRust)
    }
}
