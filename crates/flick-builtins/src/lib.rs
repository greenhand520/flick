//! `flick-builtins` —— 随 Flick 一起提供的内置动作。
//!
//! 内置插件：**apps**（应用搜索）、**symbol**、**web_search**（网页搜索）、
//! **ocr**、**probe**（能力调用探针）与 **file_search**（本地文件搜索，
//! 搜索后端可替换）。

pub mod apps;
pub mod file_search;
pub mod ocr;
pub mod probe;
pub mod symbol;
pub mod web_favorite;

use crate::apps::AppsPlugin;
use crate::file_search::FileSearchPlugin;
use crate::ocr::OcrPlugin;
use crate::probe::ProbePlugin;
use crate::symbol::SymbolPlugin;
use flick_plugin_emoji::EmojiPlugin;
use flick_runtime::{ActionRuntime, Plugin, PluginRegistrationError};

pub use web_favorite::{PLUGIN_ID as WEB_SEARCH_PLUGIN_ID, WebFavoritePlugin};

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
/// [`Plugin::search_providers`] 自带，随插件注册一并收编，
/// 宿主不再手动注册。
pub async fn register_builtin(runtime: &ActionRuntime) {
    // 单个内置插件注册失败只记录并跳过，不影响其余插件与宿主启动。
    // 注意：`Result<(), E>` 的 `IntoIterator` 会把 `Ok(())` 当元素、
    // 把 `Err(..)` 直接丢弃，所以这里必须显式 `match`，否则只会打印
    // 成功插件的 `()`，反而吃掉真正的错误。
    let apps = AppsPlugin::default();
    let file_search = FileSearchPlugin::default();
    let plugins: [&dyn Plugin; 7] = [
        &apps,
        &SymbolPlugin,
        &EmojiPlugin,
        &WebFavoritePlugin::default(),
        &OcrPlugin,
        &ProbePlugin,
        &file_search,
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
