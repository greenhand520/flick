//! `flick-builtins` —— 随 Flick 一起提供的内置动作。
//!
//! 内置插件：**apps**（应用搜索）、**symbol**、**plugin_page**（插件页）、
//! **web_search**（网页搜索）与 **ocr**。

pub mod apps;
pub mod ocr;
pub mod plugin_page;
pub mod symbol;
pub mod url;
pub mod web_search;

use crate::apps::AppsPlugin;
use flick_runtime::{ActionRuntime, Plugin, PluginRegistrationError};

use crate::ocr::OcrPlugin;
use crate::plugin_page::PluginPagePlugin;
use crate::symbol::SymbolPlugin;
pub use web_search::{WEB_SEARCH_OPEN_ACTION_ID, WebSearchPlugin, WebSearchProvider};

/// 将所有内置插件注册到给定的运行时。
///
/// 单个内置插件注册失败（例如动作 id 与插件 id 相同、id 重复）只记录
/// 一次 `warn!` 并跳过，不影响其余插件，也不阻断宿主启动：失败记录由
/// [`ActionRuntime`] 保存，稍后随主页快照送到「我的插件」页展示。
/// 注册完成后应调用 [`ActionRuntime::activate_all_plugins`] 统一激活生命周期。
///
/// 全部插件注册完成后统一解析依赖：插件声明的必需依赖若缺失，该插件会被
/// 标记为不可用并移除其动作，同样不中断启动（一个第三方插件写错依赖不应
/// 让整个 Flick 起不来）。
///
/// 动态搜索来源（如网页搜索的 DuckDuckGo Provider）由各插件通过
/// [`flick_runtime::Plugin::search_providers`] 自带，随插件注册一并收编，
/// 宿主不再手动注册。
pub async fn register_builtin(runtime: &ActionRuntime) {
    // 单个内置插件注册失败只记录并跳过，不影响其余插件与宿主启动。
    // 注意：`Result<(), E>` 的 `IntoIterator` 会把 `Ok(())` 当元素、
    // 把 `Err(..)` 直接丢弃，所以这里必须显式 `match`，否则只会打印
    // 成功插件的 `()`，反而吃掉真正的错误。
    let apps = AppsPlugin::default();
    let plugins: [&dyn Plugin; 5] = [
        &apps,
        &SymbolPlugin,
        &PluginPagePlugin,
        &WebSearchPlugin,
        &OcrPlugin,
    ];
    for plugin in plugins {
        let plugin_id = plugin.manifest().id;
        if let Err(error) = runtime.register_plugin(plugin).await {
            tracing::warn!(%plugin_id, ?error, "skip builtin plugin after registration failure");
        }
    }
    // 全部注册完成后再解析，使结果与注册顺序无关。
    for error in runtime.resolve_dependencies().await {
        let plugin_id = match &error {
            PluginRegistrationError::DependencyMissing { plugin_id } => plugin_id.as_str(),
            _ => "unknown",
        };
        tracing::warn!(%plugin_id, ?error, "plugin dependency unresolved");
    }
}
