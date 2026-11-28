//! `flick-builtins` —— 随 Flick 一起提供的内置动作。
//!
//! 内置插件：**echo**、**host** 与 **apps**（应用搜索）。

pub mod apps;
pub mod echo;
pub mod host;
pub mod ocr;
pub mod plugin_page;
pub mod web_search;

use crate::apps::AppsPlugin;
pub use echo::{ECHO_ACTION_ID, EchoHandler, EchoPlugin};
use flick_runtime::{ActionRuntime, PluginRegistrationError};

use crate::ocr::OcrPlugin;
use crate::plugin_page::PluginPagePlugin;
pub use web_search::{WEB_SEARCH_ACTION_ID, WebSearchPlugin, WebSearchProvider};
pub use host::{HOST_ACTION_ID, HostPlugin};

/// 将所有内置动作注册到给定的运行时（echo + host + apps）。
///
/// 通过插件注册表注册 [`EchoPlugin`]、[`HostPlugin`]、[`AppsPlugin`] 与 [`PluginPagePlugin`]。`register_plugin`
/// 对重复动作 ID 返回 `IdCollision`（不做静默覆盖），因此每个运行时只应调用一次。
/// 注册完成后应调用 [`ActionRuntime::activate_all_plugins`] 统一激活生命周期。
///
/// 三个插件注册完成后统一解析依赖：插件声明的必需依赖若缺失，该插件会被
/// 标记为不可用并移除其动作，但不中断启动（一个第三方插件写错依赖不应
/// 让整个 Flick 起不来）。
pub async fn register_builtin(runtime: &ActionRuntime) -> Result<(), PluginRegistrationError> {
    runtime.register_plugin(&EchoPlugin).await?;
    runtime.register_plugin(&HostPlugin).await?;
    runtime.register_plugin(&AppsPlugin::default()).await?;
    runtime.register_plugin(&PluginPagePlugin).await?;
    runtime.register_plugin(&WebSearchPlugin).await?;
    runtime.register_plugin(&OcrPlugin).await?;
    // 全部注册完成后再解析，使结果与注册顺序无关。
    for error in runtime.resolve_dependencies().await {
        tracing::warn!(?error, "plugin dependency unresolved");
    }
    // 动态搜索来源：注册失败只告警，不影响启动。
    if let Err(error) = runtime.register_provider(std::sync::Arc::new(WebSearchProvider::default()))
    {
        tracing::warn!(%error, "web search provider registration failed");
    }
    Ok(())
}
