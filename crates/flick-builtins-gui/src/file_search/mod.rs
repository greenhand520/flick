//! 「文件搜索」三栏界面。
//!
//! 布局（仿文件管理器 + 搜索）：
//!
//! ```text
//! ┌──────────┬──────────────────────────────┬───────────────┐
//! │ 文件类型  │ 搜索框（右上：排序 / 预览）    │ 预览 / 详情    │
//! │ 全部      │ 结果列表（✓ 勾选多选）         │ 图标、名称     │
//! │ 文件夹    │ 选中行气泡（打开 / 所在文件夹） │ 路径、大小…    │
//! │ EXCEL …   │                              │               │
//! │ ＋ 管理   │ 状态行：N 项 · 后端 · 标记     │ 打开 / 按钮    │
//! └──────────┴──────────────────────────────┴───────────────┘
//! ```
//!
//! 搜索走后端的真实实现（进程内与 Provider 共用 [`shared_state`]），没有
//! 可用后端时在结果区显式提示，不做扫描降级。类型栏的增删改直接写
//! [`TypeStore`]，立即对 Provider 生效。

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use flick_builtins::file_search::backend::{self, BackendError, FileQuery};
use flick_builtins::file_search::model::FileHit;
use flick_builtins::file_search::types::{
    ALL_TYPE_ID, FILE_MANAGER_TYPE_ID, FileType, OTHER_TYPE_ID, TypeStore,
};
use flick_builtins::file_search::{FILE_SEARCH_PLUGIN_ID, SURFACE_ID, shared_state};
use std::rc::Rc;

use flick_plugin_protocol::{FooterSlot, SurfaceHost};
use flick_surface_gpui::col;
use flick_surface_gpui::{
    NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, SurfaceSearchEvent,
};
use gpui_kit::component::Sizable;
use gpui_kit::component::Size;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::*;

/// 颜色元组（与宿主题快照解耦）。
type Rgba8 = (u8, u8, u8, u8);

/// 左侧栏宽度。
const SIDEBAR_WIDTH: f32 = 150.0;
/// 右侧预览宽度。
const PREVIEW_WIDTH: f32 = 236.0;
/// 搜索框高度。
/// 结果行图标尺寸。
const ROW_ICON: f32 = 18.0;
/// 预览图标尺寸。
const PREVIEW_ICON: f32 = 72.0;
/// 后端一次最多返回多少条。
const RESULT_LIMIT: usize = 200;
/// 输入防抖（毫秒）。
///
/// 搜索在后台线程里跑，一次往返约 250ms（索引器查询 200ms + 读回），所以只
/// 丢弃「明显还在连着敲」的中间态即可；再长就会让人觉得输入被拖住。
const DEBOUNCE_MS: u64 = 90;
/// 结果缓存最多保留几条查询。
///
/// 输入往回删、来回改动同一段文字时直接复用，不必再问一次索引器。
const CACHE_ENTRIES: usize = 24;

/// 在**独立的 OS 线程**里跑一段阻塞任务（配合 [`run_async`] 驱动后端）。
///
/// 不能用 `tokio::task::spawn_blocking`：GPUI 的事件循环跑在没有 tokio
/// 运行时的线程上（daemon 里 UI 在主线程、tokio 在后台线程），调用时会
/// 直接 panic「there is no reactor running」。panic 被 `catch_unwind` 收成
/// 错误，界面照常显示失败原因而不是整个进程崩溃。
fn spawn_blocking<R, F>(task: F) -> JoinHandle<Result<R, String>>
where
    R: Send + 'static,
    F: FnOnce() -> Result<R, String> + Send + 'static,
{
    std::thread::Builder::new()
        .name("flick-file-search".into())
        .spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
                .unwrap_or_else(|_| Err("后台任务 panic".to_string()))
        })
        .expect("创建文件搜索工作线程")
}

/// 驱动一个异步动作到完成（新建 current-thread 运行时，供后台线程使用）。
///
/// 返回值是 `Result<T, String>`：运行时建不起来或动作 panic 都变成可展示的
/// 错误，而不是让界面线程崩掉。
fn run_async<T, Fut>(future: Fut) -> Result<T, String>
where
    Fut: std::future::Future<Output = T>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("创建异步运行时失败：{error}"))?;
    Ok(runtime.block_on(future))
}

/// 语义配色面板（与「网页收藏」「符号表情」保持一致）。
#[derive(Clone, Copy)]
struct Palette {
    /// 页面背景。
    bg: Rgba8,
    /// 卡片 / 结果行背景。
    card: Rgba8,
    /// 主文本色。
    text: Rgba8,
    /// 次要文本色。
    muted: Rgba8,
    /// 边框色。
    border: Rgba8,
    /// 强调色。
    accent: Rgba8,
}

impl Palette {
    /// 从宿主主题快照生成语义色板。
    fn from_snapshot(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            bg: color(palette.panel_bg),
            card: color(palette.surface),
            text: color(palette.text),
            muted: color(palette.text_muted),
            border: color(palette.border),
            accent: color(palette.accent),
        }
    }
}

/// 系统实际安装的 UI 无衬线字体族（Linux 上没有 `.SystemUIFont` 别名）。
fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", "sans-serif"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                text.split(',')
                    .next()
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| "Noto Sans CJK SC".to_string())
    })
}

/// 创建文本标签。
fn txt(s: impl Into<String>, size: f32, color: Rgba8) -> Label {
    Label::new(s.into())
        .font_family(ui_font_family())
        .text_size(px(size))
        .text_color(col(color))
}

/// 单行省略文本（长路径 / 文件名不撑破布局）。
fn ellipsis(s: impl Into<String>, size: f32, color: Rgba8) -> AnyElement {
    txt(s, size, color)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .into_any_element()
}

/// 圆角方块内的白字（占位徽标，避免为每个扩展名准备图标）。
fn badge(text: impl Into<String>, fill: Rgba8) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(ROW_ICON))
        .h(px(ROW_ICON))
        .rounded(px(4.0))
        .bg(col(fill))
        .child(txt(text, 8.0, (255, 255, 255, 255)))
        .into_any_element()
}

/// 结果类型 → 徽标文字与配色。
fn kind_badge(hit: &FileHit, palette: &Palette) -> AnyElement {
    if hit.is_dir {
        return badge("DIR", palette.accent);
    }
    let ext = hit
        .name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| !ext.is_empty() && ext.len() <= 4)
        .unwrap_or("?")
        .to_ascii_uppercase();
    let fill = match ext.as_str() {
        "PDF" => (220, 60, 55, 255),
        "DOC" | "DOCX" | "ODT" | "RTF" => (45, 100, 200, 255),
        "XLS" | "XLSX" | "CSV" | "ODS" => (40, 140, 80, 255),
        "PPT" | "PPTX" | "ODP" => (215, 110, 40, 255),
        "PNG" | "JPG" | "JPEG" | "GIF" | "WEBP" | "SVG" => (140, 70, 190, 255),
        "ZIP" | "RAR" | "7Z" | "TAR" | "GZ" => (120, 100, 60, 255),
        "RS" | "C" | "H" | "PY" | "JS" | "TS" | "GO" | "SH" => (60, 60, 70, 255),
        "MP4" | "MKV" | "AVI" | "MOV" | "WEBM" => (190, 70, 120, 255),
        "MP3" | "WAV" | "FLAC" | "OGG" | "M4A" => (190, 130, 40, 255),
        _ => palette.muted,
    };
    badge(ext, fill)
}

/// 字节数的可读形式。
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Unix 秒 → 本地日期时间（`date -d @<ts>`，拿不到就显示原值）。
fn human_time(seconds: i64) -> String {
    use std::sync::OnceLock;
    let output = std::process::Command::new("date")
        .args(["-d", &format!("@{seconds}"), "+%Y-%m-%d %H:%M"])
        .output();
    static CACHE: OnceLock<()> = OnceLock::new();
    let _ = &CACHE;
    output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| format!("@{seconds}"))
}

/// 结果排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    /// 相关度（后端顺序 / 内置打分）。
    Relevance,
    /// 文件名。
    Name,
    /// 修改时间，新的在前。
    Modified,
    /// 大小，大的在前。
    Size,
}

impl SortMode {
    /// 全部取值（菜单顺序）。
    const ALL: [Self; 4] = [Self::Relevance, Self::Name, Self::Modified, Self::Size];

    /// 展示文字。
    fn label(self) -> &'static str {
        match self {
            Self::Relevance => "相关度",
            Self::Name => "文件名",
            Self::Modified => "修改时间",
            Self::Size => "大小",
        }
    }
}

/// 搜索状态。
#[derive(Debug, Clone)]
enum SearchState {
    /// 还没搜（输入为空）。
    Idle,
    /// 搜索中（inflight）。
    Loading,
    /// 有结果。
    Ready,
    /// 后端报错。
    Failed(BackendError),
    /// 没有任何可用后端。
    NoBackend(BackendError),
}

impl SearchState {}

/// 左侧「管理」面板状态。
#[derive(Debug, Clone)]
struct TypeEditor {
    /// 正在改的类型 id；`None` 表示新增。
    target: Option<String>,
    /// 名称输入。
    name: Entity<InputState>,
    /// 扩展名输入（逗号分隔）。
    exts: Entity<InputState>,
}

/// 一次搜索的后台结果。
/// 一次成功搜索的结果，按（类型, 输入）缓存。
#[derive(Clone)]
struct CachedResults {
    /// 选中的类型 id。
    type_id: String,
    /// 输入框内容。
    query: String,
    /// 结果栏的命中（已按类型筛过）。
    hits: Vec<FileHit>,
    /// 命中总数。
    total: Option<u64>,
}

/// 从缓存里挑一条能顶上「`query` 还没搜完」的结果。
///
/// 只有「去掉末尾一个字」的前缀命中才算数：那是用户正在敲的场景；反过来
/// 删字时后面更长的结果不该被拿来充数。
fn prefix_fallback<'a>(
    cache: &'a VecDeque<CachedResults>,
    type_id: &str,
    query: &str,
) -> Option<&'a CachedResults> {
    let head = query
        .char_indices()
        .next_back()
        .map(|(index, _)| &query[..index])?;
    cache
        .iter()
        .find(|entry| entry.type_id == type_id && entry.query == head)
}

struct SearchReply {
    /// 输入框内容（用来丢弃过期结果）。
    query: String,
    /// 选中的类型 id。
    type_id: String,
    /// 结果或错误。
    result: Result<Vec<FileHit>, BackendError>,
    /// 命中总数（后端能给时）。
    total: Option<u64>,
}

/// 三栏搜索界面。
pub struct FileSearchView {
    /// 配色。
    palette: Palette,
    /// 搜索框里的当前文本。
    ///
    /// 输入框本身由宿主提供（`needs_search` + `with_search`），这里只保存
    /// 文本：宿主每次变化都推一条 `SurfaceSearchEvent`。
    query: String,
    /// 左侧选中的类型（[`ALL_TYPE_ID`] 表示全部）。
    selected_type: String,
    /// 结果。
    hits: Vec<FileHit>,
    /// 勾选（多选）。
    checked: HashSet<PathBuf>,
    /// 当前高亮的行（键盘导航与「双击打开」用）。
    focus: Option<usize>,
    /// 是否显示预览栏。
    preview: bool,
    /// 排序方式。
    sort: SortMode,
    /// 搜索状态。
    state: SearchState,
    /// 后端名（状态行展示）。
    backend_label: Option<String>,
    /// 命中总数。
    total: Option<u64>,
    /// 最近一次搜索的输入。
    last_query: String,
    /// 最近一次结果的「基准」，用来判断是否需要重新搜索。
    last_type: String,
    /// 防抖令牌：每次输入 +1，过期的任务直接退出。
    generation: u64,
    /// 已取回过结果的查询（渲染用的命中 + 总数），按访问顺序排列。
    ///
    /// 两个用途：往回删字 / 来回改同一段文字时直接复用；多敲一个字时先用
    /// 「去掉最后一个字符」的结果顶上，遮住一次往返的延迟。
    cache: VecDeque<CachedResults>,
    /// 提示条（错误 / 操作反馈）。
    notice: Option<String>,
    /// 类型管理面板。
    editor: Option<TypeEditor>,
    /// 编辑器输入框订阅。
    _editor_subscriptions: Vec<Subscription>,
    /// 宿主出口（底栏三格走这里）。
    host: Rc<dyn SurfaceHost>,
}

impl FileSearchView {
    /// 构造视图。
    ///
    /// 搜索框归宿主所有，视图只持有文本（见 [`FileSearchView::query`]）。
    fn new(palette: Palette, host: Rc<dyn SurfaceHost>) -> Self {
        Self {
            palette,
            query: String::new(),
            selected_type: ALL_TYPE_ID.to_string(),
            hits: Vec::new(),
            checked: HashSet::new(),
            focus: None,
            preview: true,
            sort: SortMode::Relevance,
            state: SearchState::Idle,
            backend_label: None,
            total: None,
            last_query: String::new(),
            last_type: String::new(),
            generation: 0,
            cache: VecDeque::new(),
            notice: None,
            editor: None,
            _editor_subscriptions: Vec::new(),
            host,
        }
    }

    /// 底栏左格：命中数。
    ///
    /// 空查询时没有结果可数，返回 `None`（底栏这一格留白）。
    fn status_text(&self) -> Option<String> {
        let shown = self.hits.len();
        let total = self.total.unwrap_or(shown as u64);
        if shown == 0 && matches!(self.state, SearchState::Idle) {
            return None;
        }
        Some(if total as usize > shown {
            format!("{shown} / {total} 个文件")
        } else {
            format!("{shown} 个文件")
        })
    }

    /// 底栏右格：提示（快捷键随宿主收集到的绑定而定，这里只报固定项）。
    fn footer_hint() -> FooterSlot {
        FooterSlot::info("回车 搜索 · esc 关闭")
    }

    /// 把当前状态推到宿主底栏。
    ///
    /// 视图回调只拿得到 `Context`，而宿主回调要 `&mut App`：先记下这一轮的
    /// 内容，再 `defer` 到 effect 末尾交给宿主，避免在视图借用期间重入。
    fn push_footer(&self, _cx: &mut Context<Self>) {
        // 协议层的宿主调用不需要 `App`：宿主自己负责把写入推迟到安全的时机
        // （见 shell 的 `DeferredHost`），这里直接写即可。
        self.host.set_status(self.status_text().map(FooterSlot::info));
        self.host.set_hint(Some(Self::footer_hint()));
    }

    /// 当前类型配置存储。
    fn store(&self) -> Arc<TypeStore> {
        shared_state().types.get()
    }

    /// 当前全部类型。
    fn types(&self) -> Vec<FileType> {
        self.store().types()
    }

    /// 选中的类型（「全部」时为 `None`）。
    fn selected_file_type(&self) -> Option<FileType> {
        if self.selected_type == ALL_TYPE_ID {
            return None;
        }
        self.store().get(&self.selected_type)
    }

    /// 宿主搜索框事件入口。
    ///
    /// - `Changed`：防抖后再搜索，避免每个字符都打一次后端；
    /// - `Cleared`：清空结果立刻回到空闲态；
    /// - `Submitted`：回车/点搜索图标，跳过防抖立即搜索。
    pub fn on_search_event(&mut self, event: SurfaceSearchEvent<'_>, cx: &mut Context<Self>) {
        match event {
            SurfaceSearchEvent::Changed { text } => {
                self.query = text.to_string();
                self.schedule_search(false, cx);
            }
            SurfaceSearchEvent::Cleared => {
                self.query.clear();
                self.schedule_search(false, cx);
            }
            SurfaceSearchEvent::Submitted { text } => {
                self.query = text.to_string();
                self.schedule_search(true, cx);
            }
        }
    }

    /// 安排一次搜索：`immediate` 为真时跳过防抖，否则等待 `DEBOUNCE_MS`。
    fn schedule_search(&mut self, immediate: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let text = self.query.trim().to_string();
        if text.is_empty() {
            self.hits.clear();
            self.checked.clear();
            self.focus = None;
            self.state = SearchState::Idle;
            self.total = None;
            self.notice = None;
            self.push_footer(cx);
            cx.notify();
            return;
        }
        self.notice = None;
        cx.notify();
        if immediate {
            self.run_search(true, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.run_search(false, cx);
                }
            });
        })
        .detach();
    }

    /// 发起一次搜索（后台线程），结果回灌到视图。
    fn run_search(&mut self, force: bool, cx: &mut Context<Self>) {
        let text = self.query.trim().to_string();
        if text.is_empty() {
            self.hits.clear();
            self.state = SearchState::Idle;
            self.push_footer(cx);
            cx.notify();
            return;
        }
        if !force
            && text == self.last_query
            && self.selected_type == self.last_type
            && matches!(self.state, SearchState::Ready | SearchState::Loading)
        {
            return;
        }
        self.last_query = text.clone();
        self.last_type = self.selected_type.clone();
        // 同一个查询以前搜过：直接换结果，不用再问索引器。
        if let Some(index) = self
            .cache
            .iter()
            .position(|entry| entry.type_id == self.last_type && entry.query == text)
        {
            if let Some(entry) = self.cache.remove(index) {
                let entry = entry.clone();
                self.cache.push_back(entry);
            }
            let cached = self.cache.back().cloned();
            if let Some(cached) = cached {
                self.apply_cached(&cached, cx);
                return;
            }
        }
        self.state = SearchState::Loading;
        // 多敲了一个字：先把上一个前缀的结果顶上去，等新结果回来再替换。
        // 顺着删字时保留原结果，避免每删一个字界面就闪空。
        if text.len() > 1
            && let Some(previous) = prefix_fallback(&self.cache, &self.last_type, &text).cloned()
        {
            self.apply_cached(&previous, cx);
        }
        cx.notify();

        let selected = self.selected_file_type();
        let query = FileQuery {
            text: text.clone(),
            exts: backend::query_exts(selected.as_ref()),
            limit: RESULT_LIMIT,
        };
        let type_id = self.selected_type.clone();
        let state = shared_state();
        // 后端的调用链是异步的，但 GPUI 主线程上没有 tokio 运行时：整段查询
        // 丢进独立线程，由它自建 current-thread 运行时驱动。
        let worker = spawn_blocking(move || {
            run_async(async move {
                let backend = match state.backend.activate().await {
                    Ok(backend) => backend,
                    Err(error) => {
                        return SearchReply {
                            query: text.clone(),
                            type_id: type_id.clone(),
                            result: Err(error),
                            total: None,
                        };
                    }
                };
                let result = backend.search(&query).await;
                let total = backend.total(&query).await;
                SearchReply {
                    query: text.clone(),
                    type_id: type_id.clone(),
                    result,
                    total,
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let reply = match worker.join() {
                Ok(Ok(reply)) => reply,
                Ok(Err(reason)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.state = SearchState::Failed(BackendError::unavailable(format!(
                            "搜索任务失败：{reason}"
                        )));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        this.state = SearchState::Failed(BackendError::unavailable("搜索任务崩溃"));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| this.apply_reply(reply, cx));
        })
        .detach();
    }

    /// 直接把一份缓存结果铺到界面上。
    fn apply_cached(&mut self, cached: &CachedResults, cx: &mut Context<Self>) {
        self.set_hits(cached.hits.clone(), cached.total, cx);
        self.state = SearchState::Ready;
    }

    /// 铺结果：清勾选、定位首行、按当前排序重排。
    fn set_hits(&mut self, hits: Vec<FileHit>, total: Option<u64>, cx: &mut Context<Self>) {
        self.hits = hits;
        self.checked.clear();
        self.focus = if self.hits.is_empty() { None } else { Some(0) };
        self.total = total;
        self.sort_results();
        self.push_footer(cx);
        cx.notify();
    }

    /// 收进缓存（同键覆盖，按访问顺序保留最近 [`CACHE_ENTRIES`] 条）。
    fn cache_put(&mut self, entry: CachedResults) {
        self.cache
            .retain(|old| !(old.type_id == entry.type_id && old.query == entry.query));
        self.cache.push_back(entry);
        while self.cache.len() > CACHE_ENTRIES {
            self.cache.pop_front();
        }
    }

    /// 应用后台结果（丢弃过期结果）。
    fn apply_reply(&mut self, reply: SearchReply, cx: &mut Context<Self>) {
        if reply.query != self.last_query || reply.type_id != self.last_type {
            return;
        }
        match reply.result {
            Ok(hits) => {
                self.backend_label = Some(
                    shared_state()
                        .backend
                        .current()
                        .map(|backend| backend.label().to_string())
                        .unwrap_or_else(|| "本地搜索".into()),
                );
                // 类型筛选在前端再做一次：后端只约束扩展名，而「文件夹 / 全部」
                // 以及用户自定义类型只能在这里判定。
                let selected = self.selected_file_type();
                let hits: Vec<FileHit> = hits
                    .into_iter()
                    .filter(|hit| hit.belongs_to(selected.as_ref()))
                    .collect();
                self.cache_put(CachedResults {
                    type_id: reply.type_id.clone(),
                    query: reply.query.clone(),
                    hits: hits.clone(),
                    total: reply.total,
                });
                self.set_hits(hits, reply.total, cx);
                self.state = SearchState::Ready;
                // 搜通了就把上次「后端未就绪」之类的提示清掉。
                self.notice = None;
            }
            Err(error) => {
                self.hits.clear();
                self.checked.clear();
                self.focus = None;
                // 后端整体不可用（没有可用实现）与单次失败区分展示。
                let no_backend = shared_state().backend.current().is_none();
                self.state = if no_backend {
                    SearchState::NoBackend(error)
                } else {
                    SearchState::Failed(error)
                };
            }
        }
        cx.notify();
    }

    /// 按当前排序方式重排。
    fn sort_results(&mut self) {
        let type_name = |hit: &FileHit| hit.name.to_lowercase();
        match self.sort {
            SortMode::Relevance => {
                // 后端顺序即相关度顺序；再按内置打分微调同分项。
                self.hits.sort_by(|a, b| {
                    b.relevance
                        .partial_cmp(&a.relevance)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            SortMode::Name => self.hits.sort_by_key(type_name),
            // 时间/大小倒序：大的、新的在前。
            SortMode::Modified => self
                .hits
                .sort_by_key(|hit| std::cmp::Reverse(hit.modified.unwrap_or(0))),
            SortMode::Size => self
                .hits
                .sort_by_key(|hit| std::cmp::Reverse(hit.size.unwrap_or(0))),
        }
    }

    /// 切换类型栏：重新搜索（「全部」也需要刷新勾选）。
    fn select_type(&mut self, type_id: String, cx: &mut Context<Self>) {
        if self.selected_type == type_id {
            return;
        }
        self.selected_type = type_id;
        self.run_search(true, cx);
    }

    /// 勾选 / 取消勾选一行。
    fn toggle_check(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(index) else {
            return;
        };
        let Some(path) = hit.path.clone() else {
            self.notice = Some("该结果没有本地路径，无法勾选".into());
            cx.notify();
            return;
        };
        if !self.checked.remove(&path) {
            self.checked.insert(path);
        }
        self.focus = Some(index);
        cx.notify();
    }

    /// 只勾选这一行。
    fn check_only(&mut self, index: usize, cx: &mut Context<Self>) {
        self.checked.clear();
        self.toggle_check(index, cx);
    }

    /// 用系统默认程序打开一个本地路径。
    ///
    /// 不能走 `flick_platform::open_url`：宿主那个入口只放行 http/https/mailto
    /// （防止插件拉起任意程序），而这里是文件搜索自己的「打开」按钮，打开的是
    /// 用户亲手选中的文件。真实路径直接交给 `xdg-open` 之类的启动器，不经过
    /// `file://` URI 转换——那样既多余，又会在路径里出现 `%` 时被二次解码。
    fn open_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match open_local_path(path) {
            Ok(()) => self.notice = None,
            Err(reason) => self.notice = Some(format!("打开失败：{reason}")),
        }
        cx.notify();
    }

    /// 打开文件所在目录。
    fn reveal_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let target = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| path.to_path_buf())
        };
        self.open_path(&target, cx);
    }

    /// 打开勾选项（或当前行）。
    fn open_current(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<PathBuf> = if self.checked.is_empty() {
            self.focus
                .and_then(|index| self.hits.get(index))
                .and_then(|hit| hit.path.clone())
                .into_iter()
                .collect()
        } else {
            self.checked.iter().cloned().collect()
        };
        for path in targets {
            self.open_path(&path, cx);
        }
    }

    /// 重新探测后端。
    fn recheck_backend(&mut self, cx: &mut Context<Self>) {
        self.notice = Some("正在重新探测搜索后端…".into());
        let state = shared_state();
        let worker = spawn_blocking(move || run_async(async move { state.backend.reset().await }));
        cx.spawn(async move |this, cx| {
            let result = match worker.join() {
                Ok(Ok(result)) => result.map(|backend| backend.label().to_string()),
                Ok(Err(reason)) => {
                    Err(BackendError::unavailable(format!("探测任务失败：{reason}")))
                }
                Err(_) => Err(BackendError::unavailable("探测任务崩溃")),
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(label) => {
                        this.notice = Some(format!("后端已就绪：{label}"));
                        this.run_search(true, cx);
                    }
                    Err(error) => this.notice = Some(format!("仍不可用：{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开类型编辑面板。
    fn edit_type(&mut self, target: Option<FileType>, window: &mut Window, cx: &mut Context<Self>) {
        let (name_text, exts_text) = match &target {
            Some(ty) => (ty.name.clone(), ty.exts.join(", ")),
            None => (String::new(), String::new()),
        };
        let (name, exts) = (
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(name_text, window, cx);
                state
            }),
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(exts_text, window, cx);
                state
            }),
        );
        self.editor = Some(TypeEditor {
            target: target.map(|ty| ty.id),
            name,
            exts,
        });
        self._editor_subscriptions.clear();
        cx.notify();
    }

    /// 提交类型编辑。
    fn commit_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        let _ = window;
        let name = editor.name.read(cx).value().to_string();
        let exts = editor.exts.read(cx).value().to_string();
        let store = self.store();
        let result = match editor.target.as_deref() {
            Some(id) => store.edit(id, &name, &exts),
            None => store.add(&name, &exts).map(|_| ()),
        };
        match result {
            Ok(()) => {
                self.editor = None;
                self._editor_subscriptions.clear();
                self.notice = Some("文件类型已保存".into());
                // 类型扩展名会影响结果归类，重搜一次保持勾选与列表一致。
                self.run_search(true, cx);
            }
            Err(reason) => self.notice = Some(reason),
        }
        cx.notify();
    }

    /// 删除类型。
    fn remove_type(&mut self, id: String, cx: &mut Context<Self>) {
        let store = self.store();
        match store.remove(&id) {
            Ok(()) => {
                if self.selected_type == id {
                    self.selected_type = ALL_TYPE_ID.to_string();
                }
                self.notice = Some("已删除文件类型".into());
                self.run_search(true, cx);
            }
            Err(reason) => self.notice = Some(reason),
        }
        cx.notify();
    }

    /// 某类型当前命中的数量（用当前结果统计；未搜索时为空）。
    fn count_for(&self, type_id: &str) -> usize {
        match type_id {
            ALL_TYPE_ID => self.hits.len(),
            _ => {
                let types = self.types();
                self.hits
                    .iter()
                    .filter(|hit| hit.type_id(&types) == type_id)
                    .count()
            }
        }
    }

    /// 左侧栏的一个条目。
    fn type_row(
        &self,
        id: &str,
        label: &str,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.selected_type == id;
        let palette = self.palette;
        let target = id.to_string();
        let mut row = div()
            .id(format!("file-search-type-{id}"))
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .hover(|style| style.bg(col(palette.bg)))
            .child(ellipsis(
                label.to_string(),
                12.0,
                if active { palette.accent } else { palette.text },
            ))
            .child(div().flex_1())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    this.select_type(target.clone(), cx);
                }),
            );
        if let Some(count) = count {
            row = row.child(txt(count.to_string(), 10.0, palette.muted));
        }
        if active {
            row = row
                .bg(col(palette.card))
                .border_1()
                .border_color(col(palette.accent));
        }
        row.into_any_element()
    }

    /// 左侧「文件类型」栏。
    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let types = self.types();
        let mut list = div()
            .id("file-search-types")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_1()
            .overflow_y_scroll()
            .scrollbar_width(px(6.0));
        list =
            list.child(self.type_row(ALL_TYPE_ID, "全部", Some(self.count_for(ALL_TYPE_ID)), cx));
        for ty in &types {
            let count = self.count_for(&ty.id);
            list = list.child(self.type_row(&ty.id, &ty.name, Some(count), cx));
        }
        let manage = div()
            .id("file-search-manage-types")
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .hover(|style| style.bg(col(palette.card)))
            .child(txt("＋ 管理文件类型", 11.0, palette.muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.edit_type(None, window, cx);
                }),
            );
        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(8.0))
            .border_r_1()
            .border_color(col(palette.border))
            .child(txt("文件类型", 10.0, palette.muted))
            .child(list)
            .child(div().h(px(1.0)).bg(col(palette.border)))
            .child(manage)
            .into_any_element()
    }

    /// 顶部行：搜索词提示 + 排序 + 预览开关。
    ///
    /// 输入框由宿主搜索栏提供（`needs_search`），这里不再自建，只回显当前
    /// 查询，让排序/预览这类结果操作仍然贴着搜索词。
    fn render_search_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let query = self.query.trim();
        let hint = if query.is_empty() {
            txt("在上方搜索框输入文件名或关键字", 11.0, palette.muted)
        } else {
            txt(format!("搜索：{query}"), 11.0, palette.muted)
        };

        // 排序做成一行小标签：点一次切到下一种。下拉菜单需要 popover 状态，
        // 对四种取值来说太重，而「点一次轮换」在这个界面里也更好按。
        let sort_label = format!("排序：{}", self.sort.label());
        let sort_badge = div()
            .id("file-search-sort")
            .flex()
            .items_center()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(col(palette.border))
            .cursor_pointer()
            .hover(|style| style.bg(col(palette.card)))
            .child(txt(sort_label, 11.0, palette.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event: &gpui::MouseDownEvent, _window, cx| {
                    let index = SortMode::ALL
                        .iter()
                        .position(|mode| *mode == this.sort)
                        .unwrap_or(0);
                    this.sort = SortMode::ALL[(index + 1) % SortMode::ALL.len()];
                    this.sort_results();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _event: &gpui::MouseDownEvent, _window, cx| {
                    this.sort = SortMode::Relevance;
                    this.sort_results();
                    cx.notify();
                }),
            );

        let preview_on = self.preview;
        let preview_toggle = div()
            .id("file-search-preview-toggle")
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(txt("预览", 11.0, palette.muted))
            .child(
                Switch::new("file-search-preview")
                    .checked(preview_on)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.preview = *checked;
                        cx.notify();
                    })),
            );

        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .child(hint)
            .child(div().flex_1())
            .child(sort_badge)
            .child(preview_toggle)
            .into_any_element()
    }

    /// 结果行。
    fn render_row(&self, index: usize, hit: &FileHit, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let checked = hit
            .path
            .as_ref()
            .is_some_and(|path| self.checked.contains(path));
        let focused = self.focus == Some(index);
        let background = if focused || checked {
            palette.card
        } else {
            palette.bg
        };
        let checkbox = Switch::new(("file-search-check", index))
            .checked(checked)
            .on_click(cx.listener(move |this, _checked: &bool, _, cx| {
                this.toggle_check(index, cx);
            }));
        let mut meta = Vec::new();
        if let Some(size) = hit.size.filter(|_| !hit.is_dir) {
            meta.push(human_size(size));
        }
        if let Some(modified) = hit.modified {
            meta.push(human_time(modified));
        }
        if meta.is_empty() {
            meta.push(if hit.is_dir {
                "文件夹".into()
            } else {
                "文件".into()
            });
        }
        let row = div()
            .id(("file-search-row", index))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(col(if focused { palette.accent } else { background }))
            .bg(col(background))
            .cursor_pointer()
            .hover(|style| style.bg(col(palette.card)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _window, cx| {
                    if event.click_count >= 2 {
                        this.open_current(cx);
                    } else {
                        this.focus = Some(index);
                        cx.notify();
                    }
                }),
            )
            .child(checkbox)
            .child(kind_badge(hit, &palette))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .overflow_hidden()
                    .child(ellipsis(hit.name.clone(), 12.0, palette.text))
                    .child(ellipsis(hit.parent_label(), 10.0, palette.muted)),
            )
            .child(txt(meta.join(" · "), 10.0, palette.muted));
        row.into_any_element()
    }

    /// 中间栏：状态提示 / 结果列表。
    fn render_results(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let typed = !self.query.trim().is_empty();
        let body: AnyElement = match (&self.state, typed) {
            (SearchState::Idle, false) => div()
                .flex()
                .items_center()
                .justify_center()
                .flex_1()
                .child(txt("输入文件名开始搜索", 12.0, palette.muted))
                .into_any_element(),
            (SearchState::Idle, true) => div().flex_1().into_any_element(),
            (SearchState::Loading, _) => div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .p(px(10.0))
                .child(txt("搜索中…", 12.0, palette.muted))
                .into_any_element(),
            (SearchState::Ready, _) if self.hits.is_empty() => div()
                .flex()
                .p(px(16.0))
                .child(txt("没有找到匹配的文件", 12.0, palette.muted))
                .into_any_element(),
            (SearchState::Ready, _) => {
                let mut list = div()
                    .id("file-search-results")
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .scrollbar_width(px(6.0));
                let hits = self.hits.clone();
                for (index, hit) in hits.iter().enumerate() {
                    list = list.child(self.render_row(index, hit, cx));
                }
                list.into_any_element()
            }
            (SearchState::Failed(error), _) => self.render_error(
                &self.backend_message("搜索失败"),
                error,
                Some((
                    "重试",
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.run_search(true, cx)),
                )),
            ),
            (SearchState::NoBackend(error), _) => self.render_error(
                // 标题带上具体后端名，例如「LocalSearch3 后端未就绪」。
                &self.backend_message("后端未就绪"),
                error,
                Some((
                    "重新探测",
                    cx.listener(|this, _: &MouseDownEvent, _, cx| this.recheck_backend(cx)),
                )),
            ),
        };

        let status = self.status_line(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .flex_1()
            .min_w(px(0.0))
            .child(self.render_search_bar(cx))
            .child(div().flex_1().min_h(px(0.0)).child(body))
            .child(status)
            .into_any_element()
    }

    /// 错误 / 无后端提示卡。
    fn render_error(
        &self,
        title: &String,
        error: &BackendError,
        action: Option<(
            &'static str,
            impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
        )>,
    ) -> AnyElement {
        let palette = self.palette;
        let card = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .m(px(12.0))
            .p(px(14.0))
            .rounded(px(10.0))
            .bg(col(palette.card))
            .border_1()
            .border_color(col(palette.border))
            .child(txt(title.to_string(), 13.0, palette.text))
            .child(txt(error.message.clone(), 11.0, palette.muted));
        if let Some((label, handler)) = action {
            let button = div()
                .id("file-search-error-action")
                .flex()
                .items_center()
                .justify_center()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(col(palette.accent))
                .cursor_pointer()
                .child(txt(label.to_string(), 11.0, (255, 255, 255, 255)))
                .on_mouse_down(MouseButton::Left, handler);
            return card.child(button).into_any_element();
        }
        card.into_any_element()
    }

    /// 后端显示名：优先取当前生效的后端，其次取注册表里的第一个候选，
    /// 保证提示里说的是「LocalSearch3」而不是笼统的「后端」。
    fn backend_name(&self) -> String {
        let state = shared_state();
        if let Some(backend) = state.backend.current() {
            return backend.label().to_string();
        }
        if let Some(label) = &self.backend_label {
            return label.clone();
        }
        state
            .backend
            .registry()
            .candidate_labels()
            .into_iter()
            .next()
            .unwrap_or_else(|| "文件搜索".into())
    }

    /// 「LocalSearch3 后端未就绪」——句子主体由调用方给，后端名统一在前。
    fn backend_message(&self, suffix: &str) -> String {
        format!("{} {suffix}", self.backend_name())
    }

    /// 状态行用的后端文案：就绪时只有名字，未就绪时附上探测失败原因。
    fn backend_status(&self) -> String {
        let state = shared_state();
        if state.backend.current().is_some() {
            return self.backend_name();
        }
        let name = self.backend_name();
        match state.backend.last_error() {
            Some(error) => format!("{name} 后端未就绪（{}）", error.message),
            None => format!("{name} 后端未就绪"),
        }
    }

    /// 状态行：数量、后端、勾选与操作按钮。
    fn status_line(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let filtered = self.selected_type != ALL_TYPE_ID;
        let shown = self.hits.len();
        let total = self.total.unwrap_or(shown as u64);
        let mut text = if filtered && total as usize != shown {
            format!("{shown} / {total} 项")
        } else {
            format!("{shown} 项")
        };
        if !self.checked.is_empty() {
            text.push_str(&format!(" · 已勾选 {}", self.checked.len()));
        }
        text.push_str(&format!(" · {}", self.backend_status()));
        if let Some(notice) = self.notice.clone() {
            text.push_str(&format!(" · {notice}"));
        }
        let has_checked = !self.checked.is_empty();
        let open = div()
            .id("file-search-open-selected")
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(col(if has_checked {
                palette.accent
            } else {
                palette.border
            }))
            .cursor_pointer()
            .child(txt(
                if has_checked {
                    "打开勾选项"
                } else {
                    "打开当前项"
                },
                10.0,
                if has_checked {
                    (255, 255, 255, 255)
                } else {
                    palette.text
                },
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.open_current(cx);
                }),
            );
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .pt(px(4.0))
            .child(txt(text, 10.0, palette.muted))
            .child(div().flex_1())
            .child(open)
            .into_any_element()
    }

    /// 右侧栏：预览 / 详情。
    fn render_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let Some(hit) = self.focus.and_then(|index| self.hits.get(index)).cloned() else {
            return div()
                .w(px(PREVIEW_WIDTH))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .border_l_1()
                .border_color(col(palette.border))
                .child(txt("选中文件查看详情", 11.0, palette.muted))
                .into_any_element();
        };
        let types = self.types();
        let type_name = types
            .iter()
            .find(|ty| ty.id == hit.type_id(&types))
            .map(|ty| ty.name.clone())
            .unwrap_or_else(|| {
                if hit.type_id(&types) == OTHER_TYPE_ID {
                    "其它".into()
                } else {
                    "文件夹".into()
                }
            });
        let mut details = div().flex().flex_col().gap(px(3.0)).w_full();
        details = details
            .child(txt("路径", 10.0, palette.muted))
            .child(ellipsis(
                hit.path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| hit.parent_label()),
                11.0,
                palette.text,
            ));
        details = details.child(txt("类型", 10.0, palette.muted)).child(txt(
            format!(
                "{type_name} · {}",
                if hit.is_dir { "文件夹" } else { "文件" }
            ),
            11.0,
            palette.text,
        ));
        if let Some(size) = hit.size.filter(|_| !hit.is_dir) {
            details = details.child(txt("大小", 10.0, palette.muted)).child(txt(
                human_size(size),
                11.0,
                palette.text,
            ));
        }
        if let Some(modified) = hit.modified {
            details = details
                .child(txt("修改时间", 10.0, palette.muted))
                .child(txt(human_time(modified), 11.0, palette.text));
        }
        if let Some(encoding) = hit.encoding.clone() {
            details = details.child(txt("编码", 10.0, palette.muted)).child(txt(
                encoding,
                11.0,
                palette.text,
            ));
        }

        let path = hit.path.clone();
        let parent = path.clone();
        let mut actions = div().flex().gap(px(6.0));
        if let Some(path) = path.clone() {
            actions = actions.child(self.action_button(
                "打开",
                palette,
                move |this, cx| {
                    this.open_path(&path, cx);
                },
                cx,
            ));
        }
        if let Some(path) = parent {
            actions = actions.child(self.action_button(
                "所在文件夹",
                palette,
                move |this, cx| {
                    this.reveal_path(&path, cx);
                },
                cx,
            ));
        }
        actions = actions.child(self.action_button(
            "仅勾选此项",
            palette,
            |this, cx| {
                if let Some(index) = this.focus {
                    this.check_only(index, cx);
                }
            },
            cx,
        ));

        div()
            .w(px(PREVIEW_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .border_l_1()
            .border_color(col(palette.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(PREVIEW_ICON + 16.0))
                    .child(kind_badge(&hit, &palette)),
            )
            .child(ellipsis(hit.name.clone(), 13.0, palette.text))
            .child(details)
            .child(div().flex_1())
            .child(actions)
            .into_any_element()
    }

    /// 小号文本按钮。
    fn action_button(
        &self,
        label: &'static str,
        palette: Palette,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(format!("file-search-action-{label}"))
            .flex()
            .items_center()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(col(palette.border))
            .cursor_pointer()
            .hover(|style| style.bg(col(palette.card)))
            .child(txt(label.to_string(), 10.0, palette.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| handler(this, cx)),
            )
            .into_any_element()
    }

    /// 类型管理面板（浮在结果区上方的一列卡片）。
    fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self.palette;
        let editor = self.editor.clone()?;
        let is_new = editor.target.is_none();
        let exts_box = Input::new(&editor.exts)
            .appearance(false)
            .rounded(px(8.0))
            .border_1()
            .border_color(col(palette.border))
            .bg(col(palette.bg))
            .px(px(8.0))
            .with_size(Size::Small);
        let types = self.types();
        let mut rows = div().flex().flex_col().gap(px(4.0));
        for ty in &types {
            let id = ty.id.clone();
            let row = div()
                .id(format!("file-search-editor-{id}"))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(|style| style.bg(col(palette.bg)))
                .child(txt(ty.name.clone(), 11.0, palette.text))
                .child(div().flex_1())
                .child(ellipsis(ty.exts.join(", "), 10.0, palette.muted));
            let edit_target = ty.clone();
            let edit = div()
                .id(format!("file-search-editor-edit-{id}"))
                .px(px(6.0))
                .cursor_pointer()
                .child(txt("编辑", 10.0, palette.accent))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.edit_type(Some(edit_target.clone()), window, cx);
                    }),
                );
            let delete_id = id.clone();
            let deletable = ty.id != FILE_MANAGER_TYPE_ID;
            let mut delete = div()
                .id(format!("file-search-editor-delete-{id}"))
                .px(px(6.0))
                .cursor_pointer()
                .child(txt(
                    if deletable { "删除" } else { "保留" },
                    10.0,
                    if deletable {
                        palette.muted
                    } else {
                        palette.border
                    },
                ));
            if deletable {
                delete = delete.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.remove_type(delete_id.clone(), cx);
                    }),
                );
            }
            rows = rows.child(row.child(edit).child(delete));
        }
        let _ = window;
        let status = match (&self.state, self.notice.as_deref()) {
            (_, Some(notice)) => txt(notice.to_string(), 10.0, palette.accent).into_any_element(),
            _ => txt(
                "扩展名逗号分隔，例如 epub, mobi；改动即时生效",
                10.0,
                palette.muted,
            )
            .into_any_element(),
        };
        let card = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .m(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(col(palette.card))
            .border_1()
            .border_color(col(palette.border))
            .child(txt(
                if is_new {
                    "新增文件类型"
                } else {
                    "修改文件类型"
                },
                12.0,
                palette.text,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(txt("名称", 10.0, palette.muted))
                            .child({
                                // 编辑内置类型时显示原名（不可改名），否则直接可输入。
                                let builtin_name = editor
                                    .target
                                    .as_ref()
                                    .and_then(|id| self.store().get(id))
                                    .filter(|ty| ty.builtin)
                                    .map(|ty| ty.name.clone());
                                let mut box_ = div().flex().items_center().gap(px(4.0));
                                if let Some(name) = builtin_name {
                                    box_ = box_.child(txt(name, 11.0, palette.text));
                                }
                                box_.child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(
                                            Input::new(&editor.name)
                                                .appearance(false)
                                                .rounded(px(8.0))
                                                .border_1()
                                                .border_color(col(palette.border))
                                                .bg(col(palette.bg))
                                                .px(px(8.0))
                                                .with_size(Size::Small),
                                        )
                                        .into_any_element(),
                                )
                                .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(txt("扩展名", 10.0, palette.muted))
                            .child(exts_box),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("file-search-editor-save")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(col(palette.accent))
                            .cursor_pointer()
                            .child(txt("保存", 11.0, (255, 255, 255, 255)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.commit_type(window, cx);
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id("file-search-editor-cancel")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(col(palette.border))
                            .cursor_pointer()
                            .child(txt("取消", 11.0, palette.muted))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.editor = None;
                                    this._editor_subscriptions.clear();
                                    cx.notify();
                                }),
                            ),
                    ),
            )
            .child(status)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .max_h(px(260.0))
                    .child(rows),
            )
            .id("file-search-editor-card");
        Some(card.into_any_element())
    }
}

/// 由路径生成 `file://` URI（percent-encode 非 ASCII 部分）。
/// 用系统默认程序打开本地路径（文件管理器用它打开目录）。
fn open_local_path(path: &Path) -> Result<(), String> {
    let target = path.to_string_lossy().to_string();
    let (program, args): (&str, Vec<String>) = if cfg!(target_os = "macos") {
        ("open", vec![target.clone()])
    } else if cfg!(target_os = "windows") {
        (
            "cmd",
            vec!["/C".into(), "start".into(), String::new(), target.clone()],
        )
    } else {
        ("xdg-open", vec![target.clone()])
    };
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("启动 {program} 失败：{error}"))
}

impl Render for FileSearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let title = txt("文件搜索", 14.0, palette.text);
        let mut middle = self.render_results(window, cx);
        let editor = self.render_editor(window, cx);
        let mut root = div()
            .flex()
            .w_full()
            .h_full()
            .bg(col(palette.bg))
            .child(self.render_sidebar(cx));
        let mut center = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(6.0))
            .p(px(10.0))
            .child(title);
        if let Some(editor) = editor {
            center = center.child(editor);
        }
        center = center.child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .child(std::mem::replace(&mut middle, div().into_any_element())),
        );
        root = root.child(center);
        if self.preview {
            root = root.child(self.render_preview(cx));
        }
        root
    }
}

/// 界面工厂。
struct FileSearchFactory;

impl NativeSurfaceFactory for FileSearchFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        let palette = Palette::from_snapshot(init.theme_snapshot);
        // 宿主出口让给视图：底栏三格由插件自己填。
        let entity = cx.new(|_cx| FileSearchView::new(palette, init.host));
        let weak = entity.downgrade();
        // 搜索框用宿主的：它已经有输入法、粘贴全选、清空按钮等行为，也保证
        // 本界面与主页的输入手感一致。
        let search_weak = entity.downgrade();
        let mut surface =
            NativeSurface::new(entity.into()).with_search(Box::new(move |cx, event| {
                let _ = search_weak.update(cx, |this, cx| {
                    this.on_search_event(event, cx);
                    cx.notify();
                });
            }));
        surface.apply_theme = Some(Box::new(move |cx, theme, _style| {
            let palette = Palette::from_snapshot(theme);
            let _ = weak.update(cx, |this, cx| {
                this.palette = palette;
                cx.notify();
            });
        }));
        surface
    }
}

/// 注册「文件搜索」界面。
pub fn register(registry: &mut flick_plugin_surface::NativeSurfaceRegistry) {
    registry.register(
        FILE_SEARCH_PLUGIN_ID,
        SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "文件搜索".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: true,
            search_placeholder: Some("搜索本地文件，回车立即搜索".into()),
            geometry: None,
            footer: true,
            settings_surface: false,
        },
        Arc::new(FileSearchFactory),
    );
}

#[cfg(test)]
mod tests {
    use super::{CACHE_ENTRIES, CachedResults, prefix_fallback, run_async, spawn_blocking};

    use super::{FileSearchView, SearchState};
    use flick_builtins::file_search::model::FileHit;
    use flick_plugin_protocol::{NoopSurfaceHost, SurfaceHost};
    use std::collections::VecDeque;
    use std::rc::Rc;

    fn entry(key: &str, query: &str) -> CachedResults {
        CachedResults {
            type_id: key.to_string(),
            query: query.to_string(),
            hits: Vec::new(),
            total: None,
        }
    }

    /// 底栏左格文案：多页结果带总数，单页只报条数，空查询不留字。
    #[test]
    fn footer_status_reports_hits() {
        let mut view = FileSearchView::new(
            super::Palette::from_snapshot(&flick_domain::theme::ThemeSnapshot::builtin(
                flick_domain::ThemeMode::Dark,
            )),
            Rc::new(NoopSurfaceHost) as Rc<dyn SurfaceHost>,
        );
        assert_eq!(view.status_text(), None, "空查询时左格留白");

        view.state = SearchState::Ready;
        assert_eq!(view.status_text().as_deref(), Some("0 个文件"));

        view.hits = vec![hit("a.rs"), hit("b.rs")];
        assert_eq!(view.status_text().as_deref(), Some("2 个文件"));

        view.total = Some(9);
        assert_eq!(view.status_text().as_deref(), Some("2 / 9 个文件"));

        assert_eq!(FileSearchView::footer_hint().text, "回车 搜索 · esc 关闭");
    }

    fn hit(path: &str) -> FileHit {
        FileHit::from_path(std::path::PathBuf::from(path))
    }

    /// 多敲一个字时，用「去掉最后一个字」的缓存结果顶上。
    #[test]
    fn prefix_fallback_matches_previous_prefix() {
        let mut cache = VecDeque::new();
        cache.push_back(entry("all", "rep"));
        let found = prefix_fallback(&cache, "all", "repo").expect("应命中前缀结果");
        assert_eq!(found.query, "rep");
        // 换个类型就不是同一份结果。
        assert!(prefix_fallback(&cache, "pdf", "repo").is_none());
        // 删字时不能用更长的结果充数。
        assert!(prefix_fallback(&cache, "all", "re").is_none());
        // 空串没有前缀。
        assert!(prefix_fallback(&cache, "all", "").is_none());
        // 不是前缀就找不到。
        assert!(prefix_fallback(&cache, "all", "xyz").is_none());
    }

    /// 回归：「打开」不能走宿主的 `open_url`（只放行 http/https/mailto），
    /// 否则打开文件会报「不支持的链接协议」。
    #[test]
    fn open_local_path_accepts_filesystem_paths() {
        let temp = tempfile::tempdir().expect("临时目录");
        let file = temp.path().join("报告 2026.txt");
        std::fs::write(&file, b"x").expect("写临时文件");
        // 只要能拉起启动器就算通过；这里只验证路径没被协议白名单拦下。
        let result = super::open_local_path(&file);
        if let Err(reason) = result {
            assert!(!reason.contains("不支持的链接协议"), "{reason}");
            assert!(!reason.contains("链接协议"), "{reason}");
        }
    }

    /// 缓存按插入顺序淘汰，容量有上限。
    #[test]
    fn cache_keeps_insertion_order() {
        let mut cache: VecDeque<CachedResults> = VecDeque::new();
        for index in 0..CACHE_ENTRIES + 2 {
            let key = format!("q{index}");
            cache.retain(|old| old.query != key);
            cache.push_back(entry("all", &key));
            while cache.len() > CACHE_ENTRIES {
                cache.pop_front();
            }
        }
        assert_eq!(cache.len(), CACHE_ENTRIES);
        assert_eq!(cache.front().map(|e| e.query.as_str()), Some("q2"));
        let last = format!("q{}", CACHE_ENTRIES + 1);
        assert_eq!(cache.back().map(|e| e.query.as_str()), Some(last.as_str()));
    }

    /// 回归：`tokio::task::spawn_blocking` 在 GPUI 回调线程上会 panic
    /// 「there is no reactor running」。这里在没有运行时的普通测试线程上跑，
    /// 确保工作线程方案不依赖调用方环境。
    #[test]
    fn spawn_blocking_works_without_runtime() {
        let worker = spawn_blocking(|| run_async(async { 7 }));
        assert_eq!(worker.join().expect("线程应正常结束"), Ok(7));
    }

    #[test]
    fn spawn_blocking_reports_panic() {
        let worker = spawn_blocking(|| -> Result<u8, String> { panic!("boom") });
        assert_eq!(
            worker.join().expect("线程应正常结束"),
            Err("后台任务 panic".to_string())
        );
    }

    #[test]
    fn run_async_reports_task_errors() {
        // 业务错误原样传出（`Ok(Err(..))`），只有运行时/线程级故障才是外层 `Err`。
        let result = run_async(async { Err::<(), String>("失败".to_string()) });
        assert_eq!(result, Ok(Err("失败".to_string())));
    }
}
