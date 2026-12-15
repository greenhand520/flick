//! 进程内插件的注册 —— `BuiltInRust` 形态。
//!
//! 进程内插件的动作在宿主进程里执行：注册时把 [`flick_plugin::Plugin::actions`]
//! 交出的处理器直接写进注册表，调用零转发。带动态搜索来源的插件走
//! [`ActionRuntime::register_plugin_with_search`] /
//! [`ActionRuntime::register_plugin_with_providers`] 收编来源；
//! 进程外插件的注册在 [`super::sub_process`]。

use std::sync::Arc;

use flick_plugin::{Plugin, PluginRegistrationError};

use crate::registry::ActionRegistry;
use crate::runtime::ActionRuntime;

impl ActionRuntime {
    /// 注册一个**自己没有动态搜索来源**的插件。
    ///
    /// 有搜索来源的插件走 [`Self::register_plugin_with_providers`]，
    /// 或者 [`Self::register_plugin_with_search`]。
    pub async fn register_plugin(&self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, Vec::new())
            .await
    }

    /// 注册插件，并一并收编它通过 [`flick_domain::SearchProviderPlugin`]
    /// 自带的动态搜索来源。
    pub async fn register_plugin_with_search<T>(
        &self,
        plugin: &T,
    ) -> Result<(), PluginRegistrationError>
    where
        T: Plugin + flick_domain::SearchProviderPlugin,
    {
        let providers = plugin.search_providers();
        self.register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, providers)
            .await
    }

    /// 注册插件并一并收编它的动态搜索来源。
    ///
    /// 搜索来源走宿主侧的 `SearchProviderPlugin` 扩展 trait：契约层不能引用
    /// `SearchProvider`（签名带 `InputContext` 与 `SearchResult`），所以由调用方
    /// 先把它取出来再传进来。
    pub async fn register_plugin_with_providers(
        &self,
        plugin: &dyn Plugin,
        kind: flick_domain::PluginKind,
        providers: Vec<Arc<dyn flick_domain::SearchProvider>>,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_providers(plugin, kind, providers)
        })
        .await
    }
}

impl ActionRegistry {
    /// 注册内置插件：统一标记为 `BuiltInRust`。
    pub fn register_plugin(&mut self, plugin: &dyn Plugin) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, flick_domain::PluginKind::BuiltInRust, Vec::new())
    }
}
