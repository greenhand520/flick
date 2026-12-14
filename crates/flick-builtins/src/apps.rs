//! 应用插件：启动时扫描 `.desktop`，通过 SearchProvider 返回应用 Execution 项。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use flick_domain::*;
use flick_runtime::{
    ActionHandler, ActionSpec, Plugin, PluginLifecycle, PluginRuntimeError, uri_to_path,
};
use flick_search::Searcher;

/// 一个可启动的桌面应用条目（扫描 `.desktop` 得到）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    /// 稳定标识，形如 `app:<desktop 文件名去扩展名>`。
    pub id: String,
    /// 展示名称（`Name` 字段）。
    pub name: String,
    /// 已去除 field codes（如 `%u`/`%f`）的启动命令。
    pub exec: String,
    /// 图标声明原文（`Icon` 字段，可选；可能是图标名、绝对路径或 SVG 文本）。
    pub icon: Option<String>,
    /// 启动扫描时已解析到的图片文件路径；无可用文件时为 `None`。
    ///
    /// 把图标解析放在启动期，避免每次搜索都重新查 icon theme。
    pub icon_path: Option<PathBuf>,
    /// 搜索关键词（`Keywords` 字段按 `;` 拆分）。
    pub keywords: Vec<String>,
}

/// 根据环境变量推断应扫描的 applications 目录。
///
/// 优先使用 `FLICK_APPS_DIRS`（以 `:` 分隔，便于测试注入）；否则按 XDG 规范组合
/// `XDG_DATA_HOME`/`HOME` 与 `XDG_DATA_DIRS`。
pub(crate) fn desktop_dirs_from_env() -> Vec<PathBuf> {
    if let Ok(raw) = std::env::var("FLICK_APPS_DIRS") {
        return raw
            .split(':')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(home).join("applications"));
    } else if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(
        data_dirs
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|d| PathBuf::from(d).join("applications")),
    );
    dirs
}

/// 扫描给定目录（递归）下的 `.desktop` 文件，返回可见应用列表。
///
/// 按扫描顺序（即 `dirs` 顺序，对应 XDG 优先级）按 `id` 去重，**先出现的胜出**；
/// 随后按名称（忽略大小写）稳定排序。
pub(crate) fn scan_apps_from_dirs(dirs: &[PathBuf]) -> Vec<DesktopApp> {
    let icons = IconResolver::from_env();
    let mut apps = Vec::new();
    for dir in dirs {
        scan_dir(dir, &icons, &mut apps);
    }
    let mut seen = HashSet::new();
    apps.retain(|app| seen.insert(app.id.clone()));
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

/// 递归扫描单个目录并收集应用。
fn scan_dir(dir: &Path, icons: &IconResolver, out: &mut Vec<DesktopApp>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir(&path, icons, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop") {
            if let Some(app) = parse_desktop(&path, icons) {
                out.push(app);
            }
        }
    }
}

/// 解析单个 `.desktop` 文件；跳过非 Application、`NoDisplay=true`、`Hidden=true` 的条目。
///
/// 只读取 `[Desktop Entry]` 组内的键，忽略 `[Desktop Action …]` 等其它组，
/// 避免子动作覆盖主条目的 Name/Exec。
fn parse_desktop(path: &Path, icons: &IconResolver) -> Option<DesktopApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut name = None;
    let mut exec = None;
    let mut icon = None;
    let mut keywords = Vec::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut is_application = false;
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 组标题行，如 `[Desktop Entry]` / `[Desktop Action new-window]`。
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = &line[1..line.len() - 1] == "Desktop Entry";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Type" => is_application = value.trim() == "Application",
            "Name" => name = Some(value.trim().to_string()),
            "Exec" => exec = Some(strip_field_codes(value.trim())),
            "Icon" => icon = Some(value.trim().to_string()),
            "Keywords" => {
                keywords = value
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "NoDisplay" => no_display = value.trim().eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.trim().eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    if !is_application || no_display || hidden {
        return None;
    }
    let name = name?;
    let exec = exec?;
    if exec.is_empty() {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy();
    let id = format!("app:{stem}");
    let icon_path = icon.as_deref().and_then(|raw| icons.resolve(raw));
    Some(DesktopApp {
        id,
        name,
        exec,
        icon,
        icon_path,
        keywords,
    })
}

/// 图标查找器：启动时收集 icon theme 目录，扫描 `.desktop` 时按名称解析文件。
#[derive(Debug, Default)]
struct IconResolver {
    /// 需要查找的目录：可能是主题目录（`<root>/hicolor`）或 pixmap 平铺目录。
    roots: Vec<IconRoot>,
}

/// 图标目录类型。
#[derive(Debug)]
enum IconRoot {
    /// 一套 icon theme（内部按 `size/context` 组织）。
    Theme(PathBuf),
    /// 平铺目录（如 `/usr/share/pixmaps`）。
    Flat(PathBuf),
}

impl IconResolver {
    /// 从 XDG 环境变量构造查找器；只做一次目录枚举。
    fn from_env() -> Self {
        let mut bases = Vec::new();
        if let Ok(home) = std::env::var("XDG_DATA_HOME") {
            bases.push(PathBuf::from(home));
        } else if let Ok(home) = std::env::var("HOME") {
            let home = PathBuf::from(home);
            bases.push(home.join(".local/share"));
            bases.push(home.join(".icons"));
        }
        bases.extend(
            std::env::var("XDG_DATA_DIRS")
                .unwrap_or_else(|_| "/usr/local/share:/usr/share".into())
                .split(':')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        );
        Self::from_bases(&bases)
    }

    fn from_bases(bases: &[PathBuf]) -> Self {
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        for base in bases {
            // `$HOME/.icons` 本身就是主题集合；普通 data dir 用 `<base>/icons`。
            let icons_root = if base.ends_with(".icons") {
                base.clone()
            } else {
                base.join("icons")
            };
            if let Ok(entries) = std::fs::read_dir(&icons_root) {
                let mut themes: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                // hicolor 是桌面环境约定的兜底主题，优先查它。
                themes.sort_by_key(|path| {
                    (
                        path.file_name().and_then(|n| n.to_str()) != Some("hicolor"),
                        path.clone(),
                    )
                });
                for theme in themes {
                    if seen.insert(theme.clone()) {
                        roots.push(IconRoot::Theme(theme));
                    }
                }
            }
            let pixmaps = base.join("pixmaps");
            if pixmaps.is_dir() && seen.insert(pixmaps.clone()) {
                roots.push(IconRoot::Flat(pixmaps));
            }
        }
        Self { roots }
    }

    /// 解析图标声明：绝对/相对路径直接校验，纯名称按 icon theme 目录查找。
    fn resolve(&self, raw: &str) -> Option<PathBuf> {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('<') {
            return None;
        }
        let path = Path::new(raw);
        if path.is_absolute() {
            return path.is_file().then(|| path.to_path_buf());
        }
        if path.is_file() {
            return Some(path.to_path_buf());
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let candidate = dir.join(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        // 纯图标名（可带扩展名）才查主题目录；带路径分隔符的相对路径不再乱猜。
        if raw.contains('/') {
            return None;
        }
        // 只有已知图片扩展名才算扩展名。图标名本身可以带点
        // （如 `org.gnome.Resources`、`ca.desrt.dconf-editor`），
        // 不能把点后面的应用名误当成扩展名。
        let explicit_ext = path.extension().and_then(|ext| ext.to_str()).filter(|ext| {
            ICON_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        });
        for root in &self.roots {
            match root {
                IconRoot::Theme(theme) => {
                    if let Some(found) = lookup_theme_icon(theme, raw, explicit_ext) {
                        return Some(found);
                    }
                }
                IconRoot::Flat(dir) => {
                    if let Some(found) = lookup_flat_icon(dir, raw, explicit_ext) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
}

/// 主题目录优先的尺寸顺序：优先 `hicolor/scalable` 的彩色 SVG，没有再退到位图。
const ICON_SIZES: &[&str] = &[
    "scalable", "256x256", "128x128", "64x64", "48x48", "32x32", "24x24", "512x512",
];
/// 支持的图标扩展名，SVG 优先。
const ICON_EXTENSIONS: &[&str] = &["svg", "png", "xpm"];

fn lookup_theme_icon(theme: &Path, raw: &str, explicit_ext: Option<&str>) -> Option<PathBuf> {
    for size in ICON_SIZES {
        for context in ["apps", "applications"] {
            let dir = theme.join(size).join(context);
            if let Some(found) = lookup_flat_icon(&dir, raw, explicit_ext) {
                return Some(found);
            }
        }
    }
    None
}

fn lookup_flat_icon(dir: &Path, raw: &str, explicit_ext: Option<&str>) -> Option<PathBuf> {
    if let Some(ext) = explicit_ext {
        let candidate = dir.join(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
        // `Icon=firefox.png` 有时实际文件名是 `firefox.svg`，继续按 stem 试其它扩展。
        let _ = ext;
    }
    // 无显式图片扩展名时，整串都是图标名；不能对 `org.gnome.Resources`
    // 调 `file_stem`，否则会错误截成 `org.gnome`。
    let stem = if explicit_ext.is_some() {
        Path::new(raw)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(raw)
    } else {
        raw
    };
    for ext in ICON_EXTENSIONS {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 去掉 Exec 中的 field codes（以 `%` 开头的 token，如 `%u`、`%f`、`%F`）。
fn strip_field_codes(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|token| !token.starts_with('%'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 应用启动动作的稳定标识符。
pub const APP_LAUNCH_ACTION_ID: &str = "flick.builtin.apps.launch";

/// 应用动态搜索来源的稳定标识符；UI 用它在结果区单独渲染「应用」小节。
pub const APP_PROVIDER_ID: &str = "flick.builtin.apps.provider";
/// 结果行绑定输入里携带「要启动哪个应用」的字段名。
pub const APP_ID_FIELD: &str = "id";

/// 单次搜索返回的最大条目数，避免结果过多压垮 UI。
const MAX_RESULTS: usize = 20;

/// 返回与查询匹配的应用（字面量/关键词忽略大小写，另支持拼音全拼与简拼）。
///
/// 复用 [`flick_search::Searcher`]：把「应用名 + 各关键词」交给统一打分，命中档位
/// 越高越靠前（精确 > 前缀 > 拼音 > 子序列），与宿主 Action 搜索口径一致。
/// 同档位时沿用索引顺序（启动时已按名称排序），并截断到 [`MAX_RESULTS`]。
fn matching_apps<'a>(
    searcher: &Searcher,
    apps: &'a [DesktopApp],
    query: &str,
) -> Vec<&'a DesktopApp> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(flick_search::score::MatchTier, usize, &'a DesktopApp)> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| {
            let fields =
                std::iter::once(app.name.as_str()).chain(app.keywords.iter().map(String::as_str));
            searcher
                .score_fields(fields, query)
                .map(|tier| (tier, index, app))
        })
        .collect();
    // 档位分降序；同档位按原索引升序（稳定保留启动期名称排序）。
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, _, app)| app)
        .collect()
}

/// 应用动态搜索来源。
///
/// Provider 只读取生命周期阶段建立的内存索引，不做磁盘 I/O；每条结果都带
/// [`ExecutionItem`]，激活时交回 `APP_SEARCH_ACTION_ID` 对应的动作处理器。
pub struct AppsProvider {
    /// 与插件生命周期共享的应用索引。
    state: Arc<RwLock<Vec<DesktopApp>>>,
    /// Provider 静态描述。
    descriptor: SearchProviderDescriptor,
    /// 共享搜索器：拼音缓存进程内复用，跨查询命中。
    searcher: Searcher,
}

impl AppsProvider {
    /// 基于共享索引构造 Provider。
    fn new(state: Arc<RwLock<Vec<DesktopApp>>>) -> Self {
        Self {
            state,
            descriptor: SearchProviderDescriptor {
                id: APP_PROVIDER_ID.to_string(),
                title: "应用".to_string(),
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: MAX_RESULTS,
                result_view: SearchResultView::Grid,
            },
            searcher: Searcher::shared(),
        }
    }
}

#[async_trait]
impl SearchProvider for AppsProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(
        &self,
        context: &InputContext,
        _settings: &ConfigSnapshot,
    ) -> Vec<SearchResult> {
        let apps = self.state.read().unwrap();
        matching_apps(&self.searcher, &apps, &context.raw_text)
            .into_iter()
            .map(|app| {
                let icon = app.icon.as_ref().and_then(|raw| {
                    if raw.trim_start().starts_with("<svg") {
                        Some(IconRef::Svg(raw.clone()))
                    } else {
                        app.icon_path
                            .as_ref()
                            .map(|path| IconRef::Path(path.to_string_lossy().into_owned()))
                    }
                });
                let icon_string = app
                    .icon_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .or_else(|| app.icon.clone());
                // 结果行自带绑定输入：`fields.id` = 要启动的应用。
                // 点它即一次该父动作的调用（统一模型），携带应用身份。
                let mut fields = std::collections::BTreeMap::new();
                fields.insert(APP_ID_FIELD.to_string(), app.id.clone());
                let input = ActionInput::plain_text(context.raw_text.clone()).with_fields(fields);
                SearchResult {
                    id: app.id.clone(),
                    title: app.name.clone(),
                    subtitle: Some(app.exec.clone()),
                    icon,
                    score: 0.0,
                    entry: Entry::Invocation(EntryInvocation {
                        action_id: ActionId::from_static(APP_LAUNCH_ACTION_ID),
                        item_id: app.id.clone(),
                        input,
                        display: Some(EntryDisplay {
                            title: app.name.clone(),
                            subtitle: Some(app.exec.clone()),
                            icon: icon_string.clone().map(IconRef::Path),
                            badge: None,
                            plugin_id: Some("flick.builtin.apps".into()),
                            plugin_name: Some("应用".into()),
                        }),
                    }),
                    group: None,
                    highlight: None,
                    facet: None,
                    source: None,
                    group_kind: ResultGroupKind::InputType,
                }
            })
            .collect()
    }
}

/// 应用插件：持有激活时构建的 `.desktop` 索引，供搜索阶段只读查询。
pub struct AppsPlugin {
    /// 与生命周期共享的应用索引（`activate` 写入，`search` 只读）。
    state: Arc<RwLock<Vec<DesktopApp>>>,
    /// 生命周期句柄，运行时据此在启动时激活插件。
    lifecycle: Arc<AppsLifecycle>,
}

impl Default for AppsPlugin {
    fn default() -> Self {
        Self::with_dirs(desktop_dirs_from_env())
    }
}

impl AppsPlugin {
    /// 以显式目录构造插件（测试可注入临时目录）。
    pub fn with_dirs(dirs: Vec<PathBuf>) -> Self {
        let state = Arc::new(RwLock::new(Vec::new()));
        Self {
            state: state.clone(),
            lifecycle: Arc::new(AppsLifecycle { state, dirs }),
        }
    }
}

impl Plugin for AppsPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.builtin.apps".into(),
            name: "应用管理".into(),
            author: "Flick".into(),
            version: "0.2.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec!["app".into(), "应用".into(), "launch".into(), "启动".into()],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],

            capabilities: vec![],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        let mut descriptor = ActionDescriptor::new(
            ActionId::from_static(APP_LAUNCH_ACTION_ID),
            "应用启动",
            vec![],
            ConcurrencyPolicy::Parallel,
        );
        descriptor.version = "0.2.0".into();
        descriptor.input_matchers = vec![InputMatcher::Over {
            label: "应用启动".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        // 应用列表改由动态 Provider 提供；该 Action 只作为结果行的重执行入口
        // （统一 `invoke`，按绑定输入里的 `id` 启动），避免同一应用同时以 Action
        // 候选与 Provider 结果出现。它是 Internal：不参与关键词召回，故无需关键词。
        descriptor.search_invocable = false;
        descriptor.visibility = ActionVisibility::Internal;
        vec![ActionSpec {
            remote: false,
            descriptor,
            handler: Arc::new(AppLaunchHandler::from_state(self.state.clone())),
        }]
    }

    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> {
        Some(self.lifecycle.clone())
    }

}
impl SearchProviderPlugin for AppsPlugin {
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>> {
        vec![Arc::new(AppsProvider::new(self.state.clone()))]
    }
}


/// 应用插件生命周期：激活时构建索引，停用时清空。
struct AppsLifecycle {
    /// 与插件共享的应用索引。
    state: Arc<RwLock<Vec<DesktopApp>>>,
    /// 待扫描的 applications 目录。
    dirs: Vec<PathBuf>,
}

#[async_trait]
impl PluginLifecycle for AppsLifecycle {
    async fn activate(&self, _ctx: PluginContext) -> Result<(), PluginRuntimeError> {
        // 在激活阶段一次性构建索引；此后搜索只读内存，不做任何磁盘 I/O。
        // 注：本 crate 未直接依赖 tokio，故此处同步扫描（仅在启动期执行一次）。
        let apps = scan_apps_from_dirs(&self.dirs);
        *self.state.write().unwrap() = apps;
        Ok(())
    }

    async fn deactivate(&self) -> Result<(), PluginRuntimeError> {
        self.state.write().unwrap().clear();
        Ok(())
    }
}

/// 应用搜索处理器：只读索引，返回 `Data` 数组执行项。
struct AppLaunchHandler {
    /// 与插件共享的应用索引。
    state: Arc<RwLock<Vec<DesktopApp>>>,
    /// 共享搜索器（搜索阶段复用同一套拼音缓存）。
    searcher: Searcher,
}

impl AppLaunchHandler {
    fn from_state(state: Arc<RwLock<Vec<DesktopApp>>>) -> Self {
        Self {
            state,
            searcher: Searcher::shared(),
        }
    }
}

#[async_trait]
impl ActionHandler for AppLaunchHandler {
    /// 统一入口，按绑定输入是否带 `id` 分两路：
    ///
    /// - 带 `fields.id`：这是点结果行的重执行，按 Exec 启动该应用（唯一有副作用
    ///   的路径）；附件非空时把文件路径追加为启动参数（「用这个应用打开文件」）。
    /// - 不带 `id`：搜索框直接调用，返回 `Data` 数组（搜索阶段候选）。
    async fn invoke(
        &self,
        request: ActionRequest,
        _: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        // 重执行：`fields.id` 指向要启动的应用。
        if let Some(app_id) = request.input.field(APP_ID_FIELD).map(str::to_string) {
            let exec = {
                let apps = self.state.read().unwrap();
                apps.iter()
                    .find(|app| app.id == app_id)
                    .map(|app| app.exec.clone())
            };
            let Some(exec) = exec else {
                return Err(ActionError::Unavailable {
                    reason: format!("应用 {app_id} 已不存在"),
                });
            };
            let Some(mut command) = activation_command(&exec, &request.input) else {
                return Err(ActionError::Unavailable {
                    reason: format!("无法解析应用 {app_id} 的启动命令"),
                });
            };
            command.spawn().map_err(|error| ActionError::Unavailable {
                reason: error.to_string(),
            })?;
            return Ok(ActionOutcome::Notice {
                message: format!("已启动 {app_id}"),
            });
        }

        // 搜索阶段：返回结果行数据（无副作用）。
        let apps = self.state.read().unwrap();
        let results: Vec<serde_json::Value> =
            matching_apps(&self.searcher, &apps, &request.input.text)
                .into_iter()
                .map(|app| {
                    serde_json::json!({
                        "id": app.id,
                        "title": app.name,
                        "subtitle": app.exec,
                        "icon": app
                            .icon_path
                            .as_ref()
                            .map(|path| path.to_string_lossy().into_owned())
                            .or_else(|| app.icon.clone()),
                    })
                })
                .collect();
        Ok(ActionOutcome::Data(serde_json::Value::Array(results)))
    }
}

/// 从输入附件解析出本地路径；非 `file://` URI 或解码失败时跳过该附件。
///
/// `InputType` 没有独立的目录变体，目录由 `FileInput::is_dir` 标记，
/// 因此这里不按 `kind` 过滤，只看 `files` 是否为空。
fn attachment_paths(input: &ActionInput) -> Vec<PathBuf> {
    input
        .files
        .iter()
        .filter_map(|file| {
            let path = uri_to_path(&file.uri);
            if path.is_none() {
                tracing::warn!(uri = %file.uri, "skip attachment with unsupported uri");
            }
            path
        })
        .collect()
}

/// 构造启动命令：应用自身参数在前，附件路径追加在后。
///
/// 首个 token 为可执行文件；命令行按空白拆分（`.desktop` 的 `Exec` 已在
/// 扫描阶段去掉 field codes）。附件为空时与旧行为完全一致。
fn activation_command(exec: &str, input: &ActionInput) -> Option<std::process::Command> {
    let mut parts = exec.split_whitespace();
    let program = parts.next()?;
    let mut command = std::process::Command::new(program);
    command.args(parts);
    command.args(attachment_paths(input));
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn test_ctx() -> PluginContext {
        PluginContext::new(
            uncancelable(),
            ConfigSnapshot::empty(),
            "flick.builtin.apps",
            Arc::new(NoopPaths),
        )
    }

    fn write_desktop(dir: &Path, file: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(file), body).unwrap();
    }

    #[test]
    fn scans_visible_application_entries() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        write_desktop(
            &apps_dir,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %u\nIcon=firefox\nKeywords=web;browser;\n",
        );
        write_desktop(
            &apps_dir,
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nNoDisplay=true\n",
        );
        let apps = scan_apps_from_dirs(&[apps_dir]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].exec, "firefox");
        assert_eq!(apps[0].keywords, vec!["web", "browser"]);
    }

    /// 回归：`[Desktop Action …]` 组不得覆盖 `[Desktop Entry]` 的 Name/Exec。
    #[test]
    fn ignores_desktop_action_groups() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        write_desktop(
            &apps_dir,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %u\nIcon=firefox\n\n[Desktop Action new-window]\nName=Open a New Window\nExec=firefox --new-window %u\n",
        );
        let apps = scan_apps_from_dirs(&[apps_dir]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].exec, "firefox");
    }

    /// 跨目录按 id 去重：先扫描的目录（XDG 高优先级）胜出。
    #[test]
    fn dedups_across_dirs_first_wins() {
        let dir = tempfile::tempdir().unwrap();
        let high = dir.path().join("high/applications");
        let low = dir.path().join("low/applications");
        // 名称故意与目录顺序相反：若「先排序后 dedup」则低优先级会胜出，本测试可捕获。
        write_desktop(
            &high,
            "aaa.desktop",
            "[Desktop Entry]\nType=Application\nName=Zeta\nExec=first\n",
        );
        write_desktop(
            &low,
            "aaa.desktop",
            "[Desktop Entry]\nType=Application\nName=Alpha\nExec=second\n",
        );
        write_desktop(
            &low,
            "bbb.desktop",
            "[Desktop Entry]\nType=Application\nName=Bbb\nExec=bbb\n",
        );
        let apps = scan_apps_from_dirs(&[high, low]);
        assert_eq!(apps.len(), 2);
        let aaa = apps.iter().find(|a| a.id == "app:aaa").unwrap();
        assert_eq!(aaa.name, "Zeta");
        assert_eq!(aaa.exec, "first");
        assert!(apps.iter().any(|a| a.id == "app:bbb"));
    }

    /// 应用搜索同时支持字面量（英文名）与拼音（中文名）匹配。
    #[tokio::test]
    async fn app_search_matches_literal_and_pinyin() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        write_desktop(
            &apps_dir,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %u\nIcon=firefox\n",
        );
        write_desktop(
            &apps_dir,
            "huohu.desktop",
            "[Desktop Entry]\nType=Application\nName=火狐浏览器\nExec=firefox\n",
        );
        let plugin = AppsPlugin::with_dirs(vec![apps_dir]);
        plugin.lifecycle.activate(test_ctx()).await.unwrap();
        let handler = AppLaunchHandler::from_state(plugin.state.clone());
        let request = ActionRequest {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static(APP_LAUNCH_ACTION_ID),
            input: ActionInput::plain_text("fire"),
            source: ActionSource::SearchRoute,
            deadline: Deadline::from_secs(1),
        };
        let outcome = handler.invoke(request, test_ctx()).await.unwrap();
        let ActionOutcome::Data(value) = outcome else {
            panic!("expected Data")
        };
        assert!(
            value
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["title"] == "Firefox")
        );

        let request = ActionRequest {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static(APP_LAUNCH_ACTION_ID),
            input: ActionInput::plain_text("huo"),
            source: ActionSource::SearchRoute,
            deadline: Deadline::from_secs(1),
        };
        let outcome = handler.invoke(request, test_ctx()).await.unwrap();
        let ActionOutcome::Data(value) = outcome else {
            panic!("expected Data")
        };
        assert!(
            value
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["title"] == "火狐浏览器")
        );
    }

    /// `Hidden=true` 与非 Application 条目应被跳过。
    #[test]
    fn skips_hidden_and_non_application() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        write_desktop(
            &apps_dir,
            "visible.desktop",
            "[Desktop Entry]\nType=Application\nName=Visible\nExec=visible\n",
        );
        write_desktop(
            &apps_dir,
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nHidden=true\n",
        );
        write_desktop(
            &apps_dir,
            "link.desktop",
            "[Desktop Entry]\nType=Link\nName=Link\nExec=link\n",
        );
        let apps = scan_apps_from_dirs(&[apps_dir]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Visible");
    }

    /// 附件路径按顺序追加在应用自身参数之后。
    #[test]
    fn activation_command_appends_attachment_paths() {
        let input = ActionInput {
            kind: InputType::Files,
            text: "file:///tmp/a.txt".into(),
            image: None,
            files: vec![
                FileInput {
                    uri: "file:///tmp/a.txt".into(),
                    display_name: "a.txt".into(),
                    extension: Some("txt".into()),
                    is_dir: false,
                    mime: Some("text/plain".into()),
                },
                FileInput {
                    uri: "file:///tmp/b%20c.md".into(),
                    display_name: "b c.md".into(),
                    extension: Some("md".into()),
                    is_dir: false,
                    mime: None,
                },
            ],
            fields: std::collections::BTreeMap::new(),
        };

        let command = activation_command("firefox --new-window", &input).expect("command");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["--new-window", "/tmp/a.txt", "/tmp/b c.md"]);
    }

    /// 无附件时行为不变：只带应用自身参数。
    #[test]
    fn activation_command_without_attachments_keeps_app_args() {
        let command =
            activation_command("firefox --new-window", &ActionInput::none()).expect("command");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["--new-window"]);
    }

    /// 无法解码的 URI 跳过，不影响其余附件。
    #[test]
    fn activation_command_skips_undecodable_attachment() {
        let input = ActionInput {
            kind: InputType::Files,
            text: String::new(),
            image: None,
            files: vec![
                FileInput {
                    uri: "https://example.com/a.txt".into(),
                    display_name: "a.txt".into(),
                    extension: Some("txt".into()),
                    is_dir: false,
                    mime: None,
                },
                FileInput {
                    uri: "file:///tmp/ok.txt".into(),
                    display_name: "ok.txt".into(),
                    extension: Some("txt".into()),
                    is_dir: false,
                    mime: None,
                },
            ],
            fields: std::collections::BTreeMap::new(),
        };

        let command = activation_command("firefox", &input).expect("command");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["/tmp/ok.txt"]);
    }

    #[test]
    fn icon_resolver_finds_theme_icon_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let icon_dir = dir.path().join("icons/hicolor/128x128/apps");
        std::fs::create_dir_all(&icon_dir).unwrap();
        let icon = icon_dir.join("firefox.png");
        std::fs::write(&icon, b"png").unwrap();
        let resolver = IconResolver::from_bases(&[dir.path().to_path_buf()]);
        assert_eq!(resolver.resolve("firefox"), Some(icon));
    }

    #[test]
    fn icon_resolver_accepts_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let icon = dir.path().join("custom.svg");
        std::fs::write(&icon, b"<svg/>").unwrap();
        let resolver = IconResolver::from_bases(&[]);
        assert_eq!(resolver.resolve(icon.to_str().unwrap()), Some(icon));
    }

    #[test]
    fn scan_resolves_absolute_app_icon_path() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("applications");
        let icon = dir.path().join("custom.png");
        std::fs::write(&icon, b"png").unwrap();
        write_desktop(
            &apps_dir,
            "custom.desktop",
            &format!(
                "[Desktop Entry]\nType=Application\nName=Custom\nExec=custom\nIcon={}\n",
                icon.display()
            ),
        );
        let apps = scan_apps_from_dirs(&[apps_dir]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].icon_path.as_deref(), Some(icon.as_path()));
    }

    #[test]
    fn icon_resolver_prefers_scalable_svg_over_png() {
        let dir = tempfile::tempdir().unwrap();
        let svg_dir = dir.path().join("icons/hicolor/scalable/apps");
        let png_dir = dir.path().join("icons/hicolor/128x128/apps");
        std::fs::create_dir_all(&svg_dir).unwrap();
        std::fs::create_dir_all(&png_dir).unwrap();
        let svg = svg_dir.join("firefox.svg");
        std::fs::write(&svg, b"<svg/>").unwrap();
        std::fs::write(png_dir.join("firefox.png"), b"png").unwrap();
        let resolver = IconResolver::from_bases(&[dir.path().to_path_buf()]);
        assert_eq!(resolver.resolve("firefox"), Some(svg));
    }

    #[test]
    fn icon_resolver_finds_icon_name_with_dots() {
        let dir = tempfile::tempdir().unwrap();
        let icon_dir = dir.path().join("icons/hicolor/scalable/apps");
        std::fs::create_dir_all(&icon_dir).unwrap();
        let icon = icon_dir.join("org.gnome.Resources.svg");
        std::fs::write(&icon, b"<svg/>").unwrap();
        let resolver = IconResolver::from_bases(&[dir.path().to_path_buf()]);
        assert_eq!(resolver.resolve("org.gnome.Resources"), Some(icon));
    }
}
