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
use flick_runtime::{ActionRuntime, Plugin, PluginRegistrationError};

pub use web_favorite::{PLUGIN_ID as WEB_SEARCH_PLUGIN_ID, WebFavoritePlugin};

pub async fn register_builtin(runtime: &ActionRuntime) {
    // 单个内置插件注册失败只记录并跳过，不影响其余插件与宿主启动。
    // 注意：`Result<(), E>` 的 `IntoIterator` 会把 `Ok(())` 当元素、
    // 把 `Err(..)` 直接丢弃，所以这里必须显式 `match`，否则只会打印
    // 成功插件的 `()`，反而吃掉真正的错误。
    macro_rules! register {
        ($plugin:expr) => {{
            let plugin = $plugin;
            let plugin_id = plugin.manifest().id;
            if let Err(error) = runtime.register_plugin(&plugin).await {
                tracing::warn!(%plugin_id, ?error, "skip builtin plugin after registration failure");
            }
        }};
    }
    register!(AppsPlugin::default());
    // register!(SymbolPlugin);
    // Emoji 不在这里：它已经独立成进程外插件，由 `~/.config/flick/plugins/
    // sub_process/` 下那份清单注册。进程内再注册一份会撞 id——宿主先注册
    // 这里，扫描时那份就报 `PluginIdCollision`，插件永远出不来。
    register!(WebFavoritePlugin::default());
    register!(OcrPlugin);
    register!(ProbePlugin);
    register!(FileSearchPlugin::default());
    // 全部注册完成后再解析，使结果与注册顺序无关。
    for error in runtime.resolve_dependencies().await {
        let plugin_id = match &error {
            PluginRegistrationError::DependencyMissing { plugin_id } => plugin_id.as_str(),
            _ => "unknown",
        };
        tracing::warn!(%plugin_id, ?error, "plugin dependency unresolved");
    }
}
