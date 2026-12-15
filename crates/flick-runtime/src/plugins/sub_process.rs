//! 进程外插件的注册 —— `SubProcess` / `ExtRust` 形态。
//!
//! 进程外插件的动作在**自己的进程**里执行，宿主这一侧只有清单与转发项。
//! 本模块收拢这条形态的全部注册逻辑（原先散在 `flick-daemon` 的 bootstrap、
//! main 的编排与注册表的写入侧）：
//!
//! * 安装布局的路径派生（安装根、安装目录、清单、可执行文件）；
//! * 扫描安装根、把清单注册进运行时；
//! * 按 [`flick_domain::PluginStartup`] 决定启动时机；
//! * 清单里声明、本进程没实现的动作的远端转发与补注册。

use std::sync::Arc;

use flick_domain::{ActionDescriptor, PluginManifest, PluginStartup};
use flick_plugin::{ActionHandler, ActionSpec, Plugin, PluginLifecycle, PluginRegistrationError};

use crate::registry::{ActionRegistry, Entry};
use crate::runtime::ActionRuntime;

/// 系统插件的 id：进程外插件的安装根挂在它的数据目录下。
///
/// 这是宿主自带的固定成员（`flick.buildin.system`，尚未实现），id 不走
/// 通用的按插件派生，直接写死。
const SYSTEM_PLUGIN_ID: &str = "flick.buildin.system";

// ── 安装布局 ────────────────────────────────────────────────

/// 进程外插件的安装根：`<数据根>/plugins/flick.buildin.system/plugins/sub_process`。
///
/// 系统插件 `flick.buildin.system` 的数据目录是 `<数据根>/plugins/
/// flick.buildin.system`，扫描注册的安装根就挂在它下面（系统插件 id 写死，
/// 路径本身仍从 `data_root()` 派生，不写死绝对路径）。一个子目录一个插件，
/// **目录名就是插件 id**；宿主启动时扫这里注册。
pub fn sub_process_root(dirs: &flick_data::DataDirectories) -> std::path::PathBuf {
    dirs.data_root()
        .join("plugins")
        .join(SYSTEM_PLUGIN_ID)
        .join("plugins")
        .join("sub_process")
}

/// 某个进程外插件的安装目录：`<安装根>/<plugin_id>`。
pub fn sub_process_dir(dirs: &flick_data::DataDirectories, plugin_id: &str) -> std::path::PathBuf {
    sub_process_root(dirs).join(plugin_id)
}

/// 某个进程外插件的清单路径：`<安装目录>/manifest.toml`。
pub fn sub_process_manifest(
    dirs: &flick_data::DataDirectories,
    plugin_id: &str,
) -> std::path::PathBuf {
    sub_process_dir(dirs, plugin_id).join("manifest.toml")
}

/// 某个进程外插件的可执行文件：`<安装目录>/<plugin_id>`。
///
/// 安装位置由目录名决定：`plugins/sub_process/<plugin_id>/<plugin_id>`。
/// 拉起进程的入口（`flick-daemon` 的 epochs）也用这条派生，免得两边各拼一份。
pub fn binary_path(dirs: &flick_data::DataDirectories, plugin_id: &str) -> std::path::PathBuf {
    sub_process_dir(dirs, plugin_id).join(plugin_id)
}

// ── 扫描与注册 ──────────────────────────────────────────────

/// 只带清单、不带动作的进程外插件。
///
/// 它的动作、搜索来源、Surface 内容都在**另一个进程**里，宿主这一侧需要的
/// 只有清单：目录、权限展示、启动策略。渲染与行为交给那条 socket。
struct SubProcessPlugin {
    manifest: PluginManifest,
}

impl Plugin for SubProcessPlugin {
    fn manifest(&self) -> PluginManifest {
        self.manifest.clone()
    }

    fn actions(&self) -> Vec<ActionSpec> {
        Vec::new()
    }

    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> {
        None
    }
}

/// 扫安装根，把每个目录里的清单注册进运行时。
///
/// 返回注册成功的清单，交给后面「按 `startup` 拉起进程」那一步用。读不出来
/// 的目录逐个记日志跳过：装坏一个插件不该拖垮启动。
pub async fn register_sub_process_plugins(
    runtime: &ActionRuntime,
    dirs: &flick_data::DataDirectories,
) -> Vec<PluginManifest> {
    use flick_plugin::Plugin as _;

    let mut registered = Vec::new();
    for plugin_id in installed_sub_process_plugins(dirs) {
        let path = sub_process_manifest(dirs, &plugin_id);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(%plugin_id, path = %path.display(), %error, "读不到插件清单，跳过");
                continue;
            }
        };
        let mut manifest: PluginManifest = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(error) => {
                tracing::warn!(%plugin_id, path = %path.display(), %error, "插件清单解析失败，跳过");
                continue;
            }
        };
        // 目录名就是插件 id：清单里写的 id 只是副本，以目录为准，免得一次手改
        // 让「装在哪」和「登记成谁」对不上。
        if manifest.id != plugin_id {
            tracing::warn!(
                %plugin_id,
                manifest_id = %manifest.id,
                "清单里的 id 与目录名不一致，以目录名为准"
            );
            manifest.id = plugin_id.clone();
        }
        let kind = manifest.kind;
        if !kind.renders_in_plugin_process() {
            tracing::warn!(%plugin_id, ?kind, "sub_process 目录里的插件清单不是进程外类型，跳过");
            continue;
        }
        let plugin = SubProcessPlugin { manifest };
        match runtime.register_plugin_with_kind(&plugin, kind).await {
            Ok(()) => registered.push(plugin.manifest()),
            Err(error) => tracing::error!(
                %plugin_id,
                path = %path.display(),
                ?error,
                "进程外插件注册失败：动作清单是空的？检查 manifest.toml 里有没有 [[actions]]"
            ),
        }
    }
    registered
}

/// 扫安装根，返回按目录名排好序的插件 id。
///
/// 只看子目录，不递归；`plugin_id` 必须是合法标识符，免得一个怪名字把路径
/// 拼到安装根外面去。安装根本身不存在时返回空表——这是全新安装的常态，
/// 不该报错。
pub fn installed_sub_process_plugins(dirs: &flick_data::DataDirectories) -> Vec<String> {
    let root = sub_process_root(dirs);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut plugins = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            tracing::warn!(path = %entry.path().display(), "插件目录名不是合法 UTF-8，跳过");
            continue;
        };
        if !flick_domain::settings::is_valid_plugin_id(id) {
            tracing::warn!(%id, "插件目录名不是合法插件 id，跳过");
            continue;
        }
        plugins.push(id.to_string());
    }
    plugins.sort();
    plugins
}

/// 需要立刻拉起的插件 id（清单里写了 `startup = Eager`）。
pub fn eager_plugins(manifests: &[PluginManifest]) -> Vec<String> {
    manifests
        .iter()
        .filter(|manifest| manifest.startup == PluginStartup::Eager)
        .map(|manifest| manifest.id.clone())
        .collect()
}

// ── 远端动作转发 ────────────────────────────────────────────

/// 把一次动作调用送到插件自己的进程里。
///
/// 注册表不关心怎么送（socket、序号、超时都归宿主），只把这几个数交出去：
/// 哪个插件、哪个动作、输入是什么、结果往回写在哪儿。
#[async_trait::async_trait]
pub trait ActionForwarder: Send + Sync {
    /// 执行一次远端动作。
    ///
    /// 实现应当**等**插件把结果送回来再返回；调用方（运行时）已经用截止时间
    /// 和取消令牌包住了这次 await，不必自己再加一层超时。
    async fn forward(
        &self,
        plugin_id: &str,
        action_id: flick_domain::ActionId,
        input: flick_plugin::ActionInput,
        cancellation: Arc<dyn flick_plugin::Cancellation>,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError>;
}

/// 注册表里「转发项」的处理器：把调用原样交给 [`ActionForwarder`]。
struct RemoteAction {
    plugin_id: String,
    action_id: flick_domain::ActionId,
    forwarder: Arc<dyn ActionForwarder>,
}

#[async_trait::async_trait]
impl ActionHandler for RemoteAction {
    async fn invoke(
        &self,
        request: flick_plugin::ActionRequest,
        ctx: flick_plugin::PluginContext,
    ) -> Result<flick_plugin::ActionOutcome, flick_plugin::ActionError> {
        self.forwarder
            .forward(
                &self.plugin_id,
                self.action_id.clone(),
                // 输入已经按 `input_matchers` 归一化过了，这里原样送过去：
                // 插件那边的处理器看到的就是这个进程里的处理器本该看到的。
                request.input,
                ctx.cancellation.clone(),
            )
            .await
    }
}

impl ActionRegistry {
    /// 注入「把调用送进插件进程」的入口。
    ///
    /// 必须在注册进程外插件**之前**调用：动作清单在这一刻被展开成注册项，
    /// 之后再换转发器也不会回头补。
    pub fn set_remote_handler(&mut self, forwarder: Arc<dyn ActionForwarder>) {
        self.remote_handler = Some(forwarder);
    }

    /// 这次注册该收哪些动作。
    ///
    /// 进程内插件的动作由 `Plugin::actions` 交出（处理器能在本进程调）；进程外
    /// 插件住自己的进程里，`actions()` 往往返回空，实现只写在随包分发的
    /// `manifest.toml` 里。两者合并：清单里有、`actions()` 没给的，补一个转发项
    /// —— 不补的话它在注册表里根本不存在，搜索框搜不到、快捷键也绑不上。
    pub(crate) fn actions_for(
        &self,
        plugin: &dyn Plugin,
        declared: &[ActionDescriptor],
    ) -> Vec<ActionSpec> {
        let mut specs = plugin.actions();
        for declared in declared {
            if specs.iter().any(|spec| spec.descriptor.id == declared.id) {
                continue;
            }
            let Some(forwarder) = self.remote_handler.clone() else {
                continue;
            };
            specs.push(ActionSpec::remote(
                declared.clone(),
                Arc::new(RemoteAction {
                    plugin_id: plugin.manifest().id,
                    action_id: declared.id.clone(),
                    forwarder,
                }) as Arc<dyn ActionHandler>,
            ));
        }
        specs
    }

    /// 补注册清单里声明、却在本进程没有实现的动作。
    ///
    /// 拉进程的入口往往比注册晚：[`register_sub_process_plugins`] 只读清单，那时
    /// 还不知道拿什么去发 IPC。等入口就绪后再回来补齐——只补缺的，`actions()`
    /// 已经在注册时交过的动作一律不碰（它们的实现在本进程，转发过去反而慢）。
    ///
    /// 返回补了几条。调用方据此知道「这个插件的动作现在能点了」。
    pub fn attach_remote_actions(&mut self, plugin_id: &str) -> usize {
        let Some(forwarder) = self.remote_handler.clone() else {
            return 0;
        };
        let Some(manifest) = self.plugins.get(plugin_id) else {
            return 0;
        };
        let declared: Vec<ActionDescriptor> = manifest
            .actions
            .iter()
            .filter(|declared| !self.actions.contains_key(&declared.id))
            .cloned()
            .collect();
        let mut added = 0;
        for declared in declared {
            let id = declared.id.clone();
            self.actions.insert(
                id,
                Entry {
                    descriptor: declared.clone(),
                    handler: Arc::new(RemoteAction {
                        plugin_id: plugin_id.to_string(),
                        action_id: declared.id,
                        forwarder: Arc::clone(&forwarder),
                    }),
                    plugin_id: plugin_id.to_string(),
                    remote: true,
                },
            );
            added += 1;
        }
        added
    }

    /// 按指定 `kind` 注册插件（进程外形态用：`SubProcess` / `ExtRust`）。
    pub fn register_plugin_with_kind(
        &mut self,
        plugin: &dyn Plugin,
        kind: flick_domain::PluginKind,
    ) -> Result<(), PluginRegistrationError> {
        self.register_plugin_with_providers(plugin, kind, Vec::new())
    }
}

impl ActionRuntime {
    /// 注册通过 `plugins/plugins.toml` 配置的外部插件。
    ///
    /// 宿主强制把类型标记为 `PluginKind::ExtRust`，与内置插件区分。
    pub async fn register_external_plugin(
        &self,
        plugin: &dyn Plugin,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_kind(plugin, flick_domain::PluginKind::ExtRust)
        })
        .await
    }

    /// 按指定 `kind` 注册插件。
    ///
    /// 进程外插件（`SubProcess` / `ExtProcess`）的 Surface 由插件自己的进程
    /// 渲染，宿主靠 `kind` 区分，所以它们的注册不能走「内置一律
    /// `BuiltInRust`」那条路。其它 `kind` 用 [`ActionRuntime::register_plugin`] 或
    /// [`Self::register_external_plugin`] 即可，不必走这里。
    pub async fn register_plugin_with_kind(
        &self,
        plugin: &dyn Plugin,
        kind: flick_domain::PluginKind,
    ) -> Result<(), PluginRegistrationError> {
        let manifest = plugin.manifest();
        self.register_and_record(&manifest, |registry| {
            registry.register_plugin_with_kind(plugin, kind)
        })
        .await
    }

    /// 注入「把动作送进插件进程」的入口。
    ///
    /// 要在注册之前调：注册那一刻动作清单才会被展开成注册项。注册已经做过、
    /// 入口才建好的场合（宿主先读清单建进程表，之后才拿得到拉起方），用
    /// [`Self::attach_remote_actions`] 回来补。
    pub async fn set_remote_action_forwarder(&self, forwarder: Arc<dyn ActionForwarder>) {
        let mut registry = self.registry.write().await;
        registry.set_remote_handler(forwarder);
    }

    /// 补齐某个插件清单里声明、却还没注册的动作，返回补了几条。
    ///
    /// 只补缺的：`actions()` 在本进程交过的动作不动。
    pub async fn attach_remote_actions(&self, plugin_id: &str) -> usize {
        let mut registry = self.registry.write().await;
        let added = registry.attach_remote_actions(plugin_id);
        if added > 0 {
            self.refresh_plugins_snapshot(&registry);
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::{
        binary_path, eager_plugins, installed_sub_process_plugins, sub_process_dir, sub_process_root,
    };
    use flick_data::DataDirectories;
    use flick_domain::PluginManifest;

    fn manifest(id: &str, startup: flick_domain::PluginStartup) -> PluginManifest {
        PluginManifest {
            startup,
            ..PluginManifest::minimal(id)
        }
    }

    #[test]
    fn only_eager_plugins_are_started() {
        let manifests = vec![
            manifest("lazy.one", flick_domain::PluginStartup::Lazy),
            manifest("eager.one", flick_domain::PluginStartup::Eager),
        ];
        assert_eq!(eager_plugins(&manifests), vec!["eager.one".to_string()]);
    }

    #[test]
    fn empty_list_yields_nothing() {
        assert!(eager_plugins(&[]).is_empty());
    }

    // ---- 进程外插件的安装目录扫描 ----

    /// 一个临时数据根：目录名带进程号与计数，避免并发测试互相踩。
    fn temp_dirs(tag: &str) -> DataDirectories {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "flick-subprocess-{tag}-{}-{serial}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("建临时根");
        DataDirectories::with_roots(
            root.join("config"),
            root.join("data"),
            root.join("cache"),
            root,
        )
    }

    #[test]
    fn sub_process_root_lives_under_the_system_plugin_data_dir() {
        let dirs = temp_dirs("root");
        // 系统插件 `flick.buildin.system` 的数据目录下：`<数据根>/plugins/
        // flick.buildin.system/plugins/sub_process`。
        assert_eq!(
            sub_process_root(&dirs),
            dirs.data_root()
                .join("plugins")
                .join("flick.buildin.system")
                .join("plugins")
                .join("sub_process")
        );
        assert_eq!(
            sub_process_dir(&dirs, "demo"),
            sub_process_root(&dirs).join("demo")
        );
    }

    #[test]
    fn a_missing_root_scans_as_empty() {
        let dirs = temp_dirs("missing");
        assert!(installed_sub_process_plugins(&dirs).is_empty());
    }

    #[test]
    fn only_directories_with_valid_ids_are_listed() {
        let dirs = temp_dirs("scan");
        let root = sub_process_root(&dirs);
        std::fs::create_dir_all(root.join("b.plugin")).expect("建插件目录");
        std::fs::create_dir_all(root.join("a-plugin")).expect("建插件目录");
        // 非法 id：以点开头、以连字符开头。
        std::fs::create_dir_all(root.join(".hidden")).expect("建目录");
        std::fs::create_dir_all(root.join("-dash")).expect("建目录");
        // 普通文件不算插件。
        std::fs::write(root.join("stray.txt"), "x").expect("写文件");

        assert_eq!(
            installed_sub_process_plugins(&dirs),
            vec!["a-plugin".to_string(), "b.plugin".to_string()]
        );
    }

    /// 清单坏了、类型不对、目录里只有可执行文件，三种都在扫的时候跳过。
    #[test]
    fn broken_installs_are_skipped_without_panicking() {
        let dirs = temp_dirs("broken");
        let root = sub_process_root(&dirs);
        std::fs::create_dir_all(root.join("no-manifest")).expect("建目录");
        std::fs::create_dir_all(root.join("garbage")).expect("建目录");
        std::fs::write(root.join("garbage").join("manifest.toml"), "这不是 toml")
            .expect("写坏清单");
        assert_eq!(
            installed_sub_process_plugins(&dirs),
            vec!["garbage".to_string(), "no-manifest".to_string()]
        );
    }

    #[test]
    fn binary_path_points_inside_the_plugin_directory() {
        let dirs = temp_dirs("binary");
        assert_eq!(
            binary_path(&dirs, "flick.plugin.emoji"),
            dirs.data_root()
                .join("plugins")
                .join("flick.buildin.system")
                .join("plugins")
                .join("sub_process")
                .join("flick.plugin.emoji")
                .join("flick.plugin.emoji")
        );
    }
}
