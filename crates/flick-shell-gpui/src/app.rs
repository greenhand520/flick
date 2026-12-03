//! 纯逻辑更新层：把 UI/宿主事件归约为面板事件，并计算窗口尺寸。
//! 不依赖任何 UI 框架，可直接单测。

use crate::home::{HomePage, HomeState, PanelView, home_height};
use crate::theme::Metrics;
use flick_application::presenter::{PanelAction, PanelEvent, PanelState};
use flick_domain::{
    ActionOutcome, HostToUi, SearchInputSnapshot, SurfaceContent, SurfaceSessionId, UiToHost,
};
use flick_ui::style::{SurfaceStyle, estimate_height};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 输入防抖窗口（毫秒）。仅决定何时发协议，不决定显示。
pub const DEBOUNCE_MILLIS: u64 = 150;

/// 进入 app 层的事件。
#[derive(Debug, Clone)]
pub enum UiEvent {
    InputChanged(String),
    /// UI 采集到完整输入快照（粘贴/拖拽/图片）。
    InputCaptured(SearchInputSnapshot),
    Submitted,
    EscapePressed,
    /// 退出当前 Surface 回到搜索框（面板保持可见）。
    SurfaceBack,
    /// 关闭整个插件 Surface（清空返回栈并关闭所有会话）。
    CloseSurface,
    SelectionUp,
    SelectionDown,
    DebounceElapsed {
        revision: u64,
    },
    Host(HostToUi),
    WindowClosed,
    ToggleTheme,
    DetachRequested,
    /// 点搜索框左图标进入主页（仅在查询为空时生效）。
    OpenHome,
    /// 主页返回箭头：回到搜索视图，不关闭面板。
    BackToSearch,
    /// 切换主页左侧导航的页面。
    SelectHomePage(HomePage),
    /// 节流窗口到期后重拉主页快照。
    RefreshHome,
    /// 从主页条目直接执行动作（不走候选身份校验）。
    InvokeHomeAction(flick_domain::ActionId),
}

/// 把一个自带会话的 Surface 分离为独立窗口所需的负载。
#[derive(Debug, Clone, PartialEq)]
pub struct DetachPayload {
    /// 来源 Surface 会话；缺失时只能打开无原生实现的快照窗口。
    pub session_id: Option<SurfaceSessionId>,
    pub content: SurfaceContent,
    pub needs_search: bool,
    /// Surface 声明的搜索框占位文字；None 表示使用默认「搜索」。
    pub search_placeholder: Option<String>,
    /// 提供原生实现的插件 id；None 表示只能渲染声明式内容。
    pub plugin_id: Option<String>,
    /// 原生 Surface id。
    pub surface_id: String,
    /// 原生 Surface 参数。
    pub params: std::collections::BTreeMap<String, String>,
    /// 来源 Surface 所属插件 id。
    pub from_plugin_id: Option<String>,
    /// 来源 Surface id。
    pub from_surface_id: Option<String>,
}

/// app 层要求视图层执行的效果。
#[derive(Debug, PartialEq)]
pub enum Effect {
    Send(UiToHost),
    StartDebounce {
        revision: u64,
    },
    Quit,
    Detach(DetachPayload),
    /// 延迟 `delay_ms` 后重拉主页快照（设置变更的 200ms 节流）。
    HomeRefresh {
        delay_ms: u64,
    },
}

/// 一层 Surface 历史帧；返回时恢复该帧已打开的 Surface 与查询文本。
#[derive(Clone)]
pub struct SurfaceFrameInfo {
    /// 该帧的 Surface 会话。
    pub session_id: flick_domain::SurfaceSessionId,
    /// 该帧的 Surface id。
    pub surface_id: String,
    /// 该帧已打开的 Surface（含首帧内容）。
    pub open: flick_domain::SurfaceOpen,
    /// 该帧的查询文本。
    pub query: String,
    /// 该帧是否显示宿主搜索框。
    pub surface_search: bool,
}

/// 面板状态 + 主题 + 当前视图。
pub struct AppState {
    pub panel: PanelState,
    /// 当前完整主题快照。
    pub theme: flick_domain::theme::ThemeSnapshot,
    /// 最近一次 Surface 交互失败的错误消息（面板会话内展示）。
    pub surface_error: Option<String>,
    /// 当前面板视图（搜索 / 主页）。
    pub view: PanelView,
    /// 主页视图状态。
    pub home: HomeState,
    /// 是否显示「最近使用」一行（`core.search.show_recent`）。
    pub show_recent: bool,
    /// 自动粘贴窗口（`core.search.autopaste_secs`）；`Duration::ZERO` 表示关闭。
    pub autopaste: Duration,
    /// 最近使用列表（由 `HostToUi::RecentUsed` 覆盖）。
    pub recent: Vec<flick_domain::RecentEntry>,
    /// 是否抑制宿主推送的最近使用列表。
    /// 进入主页时置位，避免返回搜索页后被迟到的 `RecentUsed` 事件重新填满。
    recent_suppressed: bool,
    /// 插件图标字节缓存，键为 manifest.icon 的原始字符串。
    pub icon_cache: HashMap<String, Option<Arc<[u8]>>>,
    /// Surface 导航返回栈；栈顶是当前 Surface 的上一帧。
    pub surface_stack: Vec<SurfaceFrameInfo>,
}

impl AppState {
    pub fn new(theme: flick_domain::theme::ThemeSnapshot) -> Self {
        Self {
            panel: PanelState::new(),
            theme,
            surface_error: None,
            view: PanelView::Search,
            home: HomeState::new(),
            show_recent: true,
            autopaste: Duration::from_secs(6),
            recent: Vec::new(),
            recent_suppressed: false,
            icon_cache: HashMap::new(),
            surface_stack: Vec::new(),
        }
    }

    /// 当前面板的 Surface 交互错误消息（若有）。
    pub fn surface_error(&self) -> Option<&str> {
        self.surface_error.as_deref()
    }

    /// 把当前 Surface 压入返回栈，并切换到新打开的 Surface。
    pub fn push_surface_frame(
        &mut self,
        from: flick_domain::SurfaceSessionId,
        open: flick_domain::SurfaceOpen,
    ) {
        if self.panel.surface_session() != Some(from) {
            self.surface_stack.clear();
        }
        let previous_query = self.panel.query.clone();
        let previous_surface_search = self.panel.surface_search();
        if let Some(prev) = self.panel.opened_surface().cloned() {
            self.surface_stack.push(SurfaceFrameInfo {
                session_id: from,
                surface_id: prev.surface_id.clone(),
                open: prev,
                query: previous_query,
                surface_search: previous_surface_search,
            });
        }
        let needs_search = open.needs_search;
        self.panel
            .restore_surface(open, String::new(), needs_search, Instant::now());
    }

    /// 弹出一层 Surface 返回栈并恢复上一帧；栈空返回 false。
    pub fn pop_surface_frame(&mut self) -> bool {
        let Some(frame) = self.surface_stack.pop() else {
            return false;
        };
        self.panel.restore_surface(
            frame.open,
            frame.query,
            frame.surface_search,
            Instant::now(),
        );
        true
    }

    /// 应用一条事件，返回视图层需执行的效果。
    pub fn update(&mut self, event: UiEvent) -> Vec<Effect> {
        // 主页相关事件只在面板可见时生效；未命中的事件继续走原有归约。
        let event = match event {
            UiEvent::OpenHome => return self.open_home(),
            UiEvent::BackToSearch => {
                self.view = PanelView::Search;
                // 从主页返回搜索时不再展示「最近使用」，保持刚进入搜索的空态。
                // 抑制标志保持置位，直到新的输入面板重新打开。
                self.recent.clear();
                return Vec::new();
            }
            UiEvent::SelectHomePage(page) => {
                self.home.page = page;
                self.home.scroll = 0.0;
                return Vec::new();
            }
            UiEvent::RefreshHome => {
                if self.view != PanelView::Home {
                    return Vec::new();
                }
                // 节流窗口到期才真正重拉，并立刻记下时间戳，
                // 避免连续的 `SettingsChanged` 每次都发请求。
                self.home.last_refresh = Some(Instant::now());
                let request_id = self.home.next_request_id();
                return vec![Effect::Send(UiToHost::HomeRequest { request_id })];
            }
            // 主页条目直接执行：主页没有查询代次，因此走独立消息而不是 `Invoke`。
            // 仍要登记 `active_invocation`，否则 presenter 会把完成结果当成过期调用丢弃。
            UiEvent::InvokeHomeAction(action_id) => {
                let invocation_id = flick_domain::InvocationId::new();
                self.panel.active_invocation = Some(invocation_id);
                return vec![Effect::Send(UiToHost::InvokeAction {
                    invocation_id,
                    action_id,
                    input: flick_domain::ActionInput::none(),
                })];
            }
            // Esc 在主页先回搜索页，再按一次才按原逻辑隐藏。
            UiEvent::EscapePressed if self.view == PanelView::Home => {
                self.view = PanelView::Search;
                // 与返回箭头一致：退出主页后不显示最近使用，抑制标志继续保持。
                self.recent.clear();
                return Vec::new();
            }
            other => other,
        };
        match event {
            UiEvent::ToggleTheme => {
                self.theme = self.theme.toggled();
                Vec::new()
            }
            UiEvent::Host(HostToUi::Shutdown) => vec![Effect::Quit],
            UiEvent::Host(host) => {
                let panel_event = match host {
                    HostToUi::ShowSearchPanel { activation_token } => {
                        self.surface_error = None;
                        // 面板重新打开视为新会话，允许再次显示最近使用。
                        self.recent_suppressed = false;
                        PanelEvent::Show { activation_token }
                    }
                    HostToUi::ShowHome { tab } => {
                        // 托盘「主页」「设置」：先让面板可见，再切到目标页。
                        // 顺序不能反 —— `enter_home` 只有在可见状态下才会发快照
                        // 请求；窗口尚未创建时也靠这一步一次到位。
                        self.surface_error = None;
                        let mut effects = self.apply_panel_event(PanelEvent::Show {
                            activation_token: None,
                        });
                        effects.extend(self.enter_home(tab.into()));
                        return effects;
                    }
                    HostToUi::HideSearchPanel => PanelEvent::Hide,
                    HostToUi::Routes { generation, items } => {
                        PanelEvent::Routes { generation, items }
                    }
                    HostToUi::ExecutionResults { generation, items } => {
                        PanelEvent::ExecutionResults { generation, items }
                    }
                    HostToUi::InvocationCompleted {
                        invocation_id,
                        outcome,
                    } => {
                        // 缓存插件页/动作 Surface 携带的图标，供头部即时渲染。
                        if let ActionOutcome::OpenSurface { params, .. } = &outcome {
                            if let Some(icon) = params.get("__flick.plugin_icon") {
                                self.icon_cache
                                    .entry(icon.clone())
                                    .or_insert_with(|| plugin_icon_bytes(icon));
                            }
                        }
                        // 主页执行的动作若产生了要展示的结果（Surface / 缺参），
                        // 必须切回搜索视图，否则结果落在主页背后看不见。
                        if self.view == PanelView::Home
                            && matches!(
                                outcome,
                                ActionOutcome::OpenSurface { .. }
                                    | ActionOutcome::NeedsInput { .. }
                            )
                        {
                            self.view = PanelView::Search;
                            self.home.scroll = 0.0;
                        }
                        PanelEvent::InvocationCompleted {
                            invocation_id,
                            outcome,
                        }
                    }
                    HostToUi::SurfaceOpened {
                        from_session_id,
                        surface_id: _,
                        open,
                    } => {
                        if let Some(from) = from_session_id {
                            self.push_surface_frame(from, open);
                        } else {
                            // 搜索面板/主页直接打开：清空旧栈并统一走 restore_surface。
                            self.surface_stack.clear();
                            self.view = PanelView::Search;
                            self.home.scroll = 0.0;
                            let needs_search = open.needs_search;
                            self.panel.restore_surface(
                                open,
                                String::new(),
                                needs_search,
                                Instant::now(),
                            );
                        }
                        return Vec::new();
                    }
                    HostToUi::SurfaceBackRequested { from_session_id } => {
                        if self.panel.surface_session() == Some(from_session_id) {
                            let child = self.panel.surface_session();
                            if self.pop_surface_frame() {
                                if let Some(child) = child {
                                    return vec![Effect::Send(UiToHost::SurfaceClosed {
                                        session_id: child,
                                    })];
                                }
                            }
                        }
                        return Vec::new();
                    }
                    HostToUi::RuntimeStatus(status) => PanelEvent::RuntimeStatus(status),
                    HostToUi::SurfaceUpdated {
                        session_id,
                        content,
                    } => {
                        // 仅当更新属于面板当前会话时才进入面板状态；
                        // 分离窗口的更新由 lib.rs 的窗口泵处理。
                        if self.panel.surface_session() == Some(session_id) {
                            self.surface_error = None;
                            PanelEvent::SurfaceUpdated { content }
                        } else {
                            return Vec::new();
                        }
                    }
                    HostToUi::SurfaceFailed {
                        session_id,
                        message,
                    } => {
                        if self.panel.surface_session() == Some(session_id) {
                            self.surface_error = Some(message);
                        }
                        return Vec::new();
                    }
                    // 主题/上限变更由 lib.rs 的窗口泵统一应用；这里仅同步本地状态，
                    // 保证单独驱动 `AppState::update` 时行为一致。
                    HostToUi::ThemeChanged { theme } => {
                        self.theme = theme;
                        return Vec::new();
                    }
                    HostToUi::ThemeImportResult { .. } => return Vec::new(),
                    // 窗口控制按钮风格由 lib.rs 的事件泵直接广播到独立窗。
                    HostToUi::WindowControlsChanged { .. } => return Vec::new(),
                    HostToUi::ResultLimitChanged { limit } => {
                        self.panel.set_result_limit(limit);
                        return Vec::new();
                    }
                    // 主页消息：快照与失败按请求序号过滤，设置变更走节流重拉。
                    HostToUi::HomeSnapshot {
                        request_id,
                        snapshot,
                    } => {
                        // 只接受不早于当前序号的响应，避免慢请求覆盖新结果。
                        if request_id < self.home.request_id {
                            return Vec::new();
                        }
                        self.home.snapshot = Some(snapshot);
                        self.home.error = None;
                        return Vec::new();
                    }
                    HostToUi::HomeSnapshotFailed {
                        request_id,
                        message,
                    } => {
                        if request_id < self.home.request_id {
                            return Vec::new();
                        }
                        self.home.error = Some(message);
                        return Vec::new();
                    }
                    HostToUi::SettingsChanged { .. } => {
                        if self.view != PanelView::Home {
                            return Vec::new();
                        }
                        let now = Instant::now();
                        let delay_ms = self.home.refresh_delay_ms(now);
                        if delay_ms == 0 {
                            self.home.last_refresh = Some(now);
                        }
                        return vec![Effect::HomeRefresh { delay_ms }];
                    }
                    HostToUi::ShowRecentChanged { enabled } => {
                        self.show_recent = enabled;
                        return Vec::new();
                    }
                    HostToUi::AutoPasteChanged { window } => {
                        self.autopaste = window;
                        return Vec::new();
                    }
                    HostToUi::AutoClearChanged { window } => {
                        self.panel.set_autoclear(window);
                        return Vec::new();
                    }
                    HostToUi::RecentUsed { items } => {
                        // 从主页返回后的迟到推送必须丢弃，否则清空的列表会被重新填满。
                        if self.recent_suppressed {
                            return Vec::new();
                        }
                        for item in &items {
                            if let Some(icon) = &item.plugin_icon {
                                self.icon_cache
                                    .entry(icon.clone())
                                    .or_insert_with(|| plugin_icon_bytes(icon));
                            }
                        }
                        self.recent = items;
                        return Vec::new();
                    }
                    HostToUi::Shutdown => unreachable!("handled above"),
                };
                self.apply_panel_event(panel_event)
            }
            UiEvent::InputChanged(text) => {
                self.surface_error = None;
                // 用户重新开始输入，解除主页返回后的最近使用抑制。
                self.recent_suppressed = false;
                self.apply_panel_event(PanelEvent::InputChanged(text))
            }
            UiEvent::InputCaptured(snapshot) => {
                self.surface_error = None;
                self.recent_suppressed = false;
                self.apply_panel_event(PanelEvent::InputCaptured(snapshot))
            }
            UiEvent::Submitted => self.apply_panel_event(PanelEvent::Submitted),
            UiEvent::EscapePressed => self.apply_panel_event(PanelEvent::EscapePressed),
            UiEvent::SurfaceBack => {
                if self.surface_stack.is_empty() {
                    // 顶层：沿用现有 presenter 的退出 Surface 逻辑（会发 SurfaceClosed）。
                    self.apply_panel_event(PanelEvent::SurfaceBack)
                } else if let Some(session_id) = self.panel.surface_session() {
                    // 非顶层：交给协调器确认后回到上一帧，由 HostToUi::SurfaceBackRequested 执行弹栈。
                    vec![Effect::Send(UiToHost::SurfaceBack {
                        from_session_id: session_id,
                    })]
                } else {
                    Vec::new()
                }
            }
            UiEvent::CloseSurface => {
                let mut effects = Vec::new();
                for frame in self.surface_stack.drain(..) {
                    effects.push(Effect::Send(UiToHost::SurfaceClosed {
                        session_id: frame.session_id,
                    }));
                }
                effects.extend(self.apply_panel_event(PanelEvent::SurfaceBack));
                effects
            }
            UiEvent::SelectionUp => self.apply_panel_event(PanelEvent::SelectionUp),
            UiEvent::SelectionDown => self.apply_panel_event(PanelEvent::SelectionDown),
            UiEvent::DebounceElapsed { revision } => {
                self.apply_panel_event(PanelEvent::DebounceFlush { revision })
            }
            UiEvent::WindowClosed => self.apply_panel_event(PanelEvent::WindowClosed),
            UiEvent::DetachRequested => {
                if let Some(open) = self.panel.opened_surface() {
                    let renderable = !open.content.body.is_empty() || open.content.title.is_some();
                    let session_id = self.panel.surface_session().or(Some(open.session_id));
                    if let Some(session_id) = session_id {
                        if renderable {
                            return vec![Effect::Detach(DetachPayload {
                                session_id: Some(session_id),
                                content: open.content.clone(),
                                needs_search: open.needs_search,
                                search_placeholder: open.search_placeholder.clone(),
                                plugin_id: open.plugin_id.clone(),
                                surface_id: open.surface_id.clone(),
                                params: open.params.clone(),
                                from_plugin_id: open.from_plugin_id.clone(),
                                from_surface_id: open.from_surface_id.clone(),
                            })];
                        }
                    }
                }
                Vec::new()
            }
            // 主页事件已在函数开头的预匹配里处理完毕。
            UiEvent::OpenHome
            | UiEvent::BackToSearch
            | UiEvent::SelectHomePage(_)
            | UiEvent::RefreshHome
            | UiEvent::InvokeHomeAction(_) => Vec::new(),
        }
    }

    /// 进入主页的概览页；同时发一次快照请求。
    ///
    /// 输入框里有文字时也允许进入：主页与搜索是并列视图，不是「空查询才可用」
    /// 的附属页面。进入前清空查询与附件，回到搜索视图时是干净的初始态。
    pub fn open_home(&mut self) -> Vec<Effect> {
        self.enter_home(HomePage::Overview)
    }

    /// 进入主页并切到指定页。
    ///
    /// 面板不可见时也照常切视图：托盘菜单可能在窗口尚未创建时就要求「打开主页」，
    /// 窗口随后的首次渲染会直接落在目标页上。
    pub fn enter_home(&mut self, page: HomePage) -> Vec<Effect> {
        if !self.panel.visible {
            // 不可见时仍先切视图，等 `Show` 事件到达后按此视图渲染。
            self.view = PanelView::Home;
            self.home.page = page;
            self.home.scroll = 0.0;
            self.home.error = None;
            self.recent_suppressed = true;
            return Vec::new();
        }
        if self.view == PanelView::Home && self.home.page == page {
            return Vec::new();
        }
        // 清空查询与附件：主页不显示搜索框，残留的输入会污染返回搜索后的状态。
        self.panel.query.clear();
        self.panel.pending_query.clear();
        self.panel.input =
            SearchInputSnapshot::text(String::new(), flick_domain::InputSource::Manual);
        self.view = PanelView::Home;
        self.home.page = page;
        self.home.scroll = 0.0;
        self.home.error = None;
        self.recent_suppressed = true;
        let request_id = self.home.next_request_id();
        vec![Effect::Send(UiToHost::HomeRequest { request_id })]
    }

    fn apply_panel_event(&mut self, event: PanelEvent) -> Vec<Effect> {
        let actions = self.panel.update_at(event, Instant::now());
        actions
            .into_iter()
            .map(|action| match action {
                PanelAction::SendToHost(message) => Effect::Send(message),
                PanelAction::StartDebounce { revision } => Effect::StartDebounce { revision },
            })
            .collect()
    }
}

/// 若最近一次调用打开了 Surface，返回其内容。
pub fn active_surface(panel: &PanelState) -> Option<&SurfaceContent> {
    let open = panel.opened_surface()?;
    // body 非空，或仅有标题（title-only）的 Surface 也可渲染。
    (!open.content.body.is_empty() || open.content.title.is_some()).then_some(&open.content)
}

/// 从 Surface 的 params 读取展示用插件标识（名称, 可选图标字符串）。
pub fn surface_display(panel: &PanelState) -> Option<(String, Option<String>)> {
    let params = &panel.opened_surface()?.params;
    let name = params.get("__flick.plugin_name")?.clone();
    let icon = params.get("__flick.plugin_icon").cloned();
    Some((name, icon))
}

/// 判断一段字节是否是可交给 SVGRenderer 的 UTF-8 SVG 文本。
///
/// 图标渲染路径只支持 SVG；应用/插件图标也可能指向 PNG 等二进制文件，
/// 若直接传给 GPUI 的 SVG 渲染器会反复打印
/// `provided data has not an UTF-8 encoding`。这里提前过滤掉非 SVG 字节。
fn is_svg_bytes(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

/// 读取插件图标字节：内联 `<svg>` 直接取字节，否则按相对可执行文件的路径读文件。
///
/// 只返回 SVG 文本；读取到的非 SVG 文件（例如 PNG）返回 `None`，避免 SVG
/// 渲染器报错。
pub fn plugin_icon_bytes(icon: &str) -> Option<Arc<[u8]>> {
    let trimmed = icon.trim_start();
    if trimmed.starts_with('<') {
        if !is_svg_bytes(trimmed.as_bytes()) {
            return None;
        }
        return Some(Arc::from(trimmed.as_bytes()));
    }
    let candidate = std::path::Path::new(icon);
    let path = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::env::current_exe().ok()?.parent()?.join(candidate)
    };
    let bytes = std::fs::read(path).ok()?;
    if !is_svg_bytes(&bytes) {
        return None;
    }
    Some(Arc::from(bytes))
}

/// 当前搜索框是否应处于禁用态（Surface 明确声明不需要搜索时）。
///
/// 统一搜索框之后输入框始终占位，只在不可搜索的 Surface 上禁用。
pub fn search_disabled(state: &AppState) -> bool {
    match active_surface(&state.panel) {
        Some(_) => !state.panel.surface_search(),
        None => false,
    }
}

/// 附件 chip 行固定高度（文件/图片存在时占用）。
pub const ATTACHMENT_ROW_HEIGHT: f32 = 24.0;
/// 剪贴板图片预览的最大高度（逻辑像素）；宽度在 view 层按 96 等比布局。
pub const ATTACHMENT_IMAGE_HEIGHT: f32 = 64.0;

/// 附件区应占的高度：图片预览优先使用 64px，普通文件 chip 使用 24px。
pub(crate) fn attachment_height(panel: &PanelState) -> f32 {
    if panel.input.image.is_some() {
        ATTACHMENT_IMAGE_HEIGHT
    } else if !panel.input.files.is_empty() {
        ATTACHMENT_ROW_HEIGHT
    } else {
        0.0
    }
}

/// 当前是否应渲染「最近使用」小节。
///
/// 查询为空、开关打开、列表非空且当前没有结果/Surface 时显示。
pub fn recent_section_visible(state: &AppState) -> bool {
    state.view == PanelView::Search
        && state.show_recent
        && !state.recent.is_empty()
        && active_surface(&state.panel).is_none()
        && state.panel.routes.is_empty()
        && state.panel.last_outcome.is_none()
}

/// 由内容计算逻辑窗口尺寸（宽, 高）。
///
/// 用 `None` 的视口上限时退回 `panel_max_height`，供旧测试与 Surface/主页路径使用。
pub fn desired_size(state: &AppState, m: &Metrics) -> (f32, f32) {
    desired_size_with_limit(state, m, None)
}

/// 由内容计算逻辑窗口尺寸，并允许搜索视图按真实视口收紧最大高度。
pub fn desired_size_with_limit(
    state: &AppState,
    m: &Metrics,
    search_max: Option<f32>,
) -> (f32, f32) {
    if state.view == PanelView::Home {
        return (m.width, home_height(m));
    }
    let panel = &state.panel;
    let attachments_h = attachment_height(panel);
    // 搜索视图四周统一使用 `padding_h`；Surface 与结果区都从输入行下方开始。
    let search_vpad = m.padding_h * 2.0;
    // Surface 优先：内容即当前动作的输出视图，替换结果列表。
    if let Some(surface) = active_surface(panel) {
        let content_h = estimate_height(surface, &SurfaceStyle::default());
        let input_h = m.input_height;
        let height = (input_h + m.content_gap + content_h + attachments_h + search_vpad)
            .min(m.panel_max_height);
        return (m.width, height.max(input_h + attachments_h + search_vpad));
    }

    let has_results = !(panel.routes.is_empty() && panel.last_outcome.is_none());
    let sections = crate::search_layout::build_result_sections(&panel.routes);
    let results_h = if has_results {
        if sections.is_empty() {
            m.row_height
        } else {
            crate::search_layout::sections_height(&sections, m)
        }
    } else {
        0.0
    };
    // 有结果时隐藏「最近使用」；空查询才显示该小节。
    let recent_h = if recent_section_visible(state) {
        crate::search_layout::recent_section_height(state.recent.len(), m)
    } else {
        0.0
    };
    let gap = if results_h > 0.0 { m.content_gap } else { 0.0 };
    let max_h = search_max.unwrap_or(m.panel_max_height);
    let height =
        (m.input_height + recent_h + gap + results_h + attachments_h + search_vpad).min(max_h);
    let minimum = (m.input_height + recent_h + attachments_h + search_vpad).min(max_h);
    (m.width, height.max(minimum))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::PANEL_WIDTH;
    use flick_domain::{ActionId, RouteItem};
    use flick_domain::{SURFACE_SCHEMA_VERSION, SurfaceContent, SurfaceNode};

    fn state() -> AppState {
        AppState::new(flick_domain::theme::ThemeSnapshot::builtin(
            flick_domain::ThemeMode::Dark,
        ))
    }

    fn test_surface(title: &str) -> flick_domain::SurfaceContent {
        flick_domain::SurfaceContent {
            schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
            title: Some(title.into()),
            body: Vec::new(),
        }
    }

    /// 构造一条「最近使用」记录用于抑制逻辑测试。
    fn test_recent_entry() -> flick_domain::RecentEntry {
        flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action"),
            title: "Demo".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1,
        }
    }

    #[test]
    fn push_surface_frame_keeps_previous_surface_for_back() {
        let mut state = state();
        let from = flick_domain::SurfaceSessionId::new();
        state.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "first".into(),
                session_id: from,
                content: test_surface("first"),
                needs_search: false,
                plugin_id: Some("demo".into()),
                params: Default::default(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        state.push_surface_frame(
            from,
            flick_domain::SurfaceOpen {
                surface_id: "second".into(),
                session_id: flick_domain::SurfaceSessionId::new(),
                content: test_surface("second"),
                needs_search: false,
                plugin_id: Some("demo".into()),
                params: Default::default(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
        );
        assert_eq!(state.surface_stack.len(), 1);
        assert_eq!(state.surface_stack[0].session_id, from);
        assert!(state.pop_surface_frame());
    }

    #[test]
    fn recent_section_adds_one_tile_row_with_header() {
        let mut s = state();
        s.recent = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action.v1.run"),
            title: "Demo".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1,
        }];
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        // 输入 64 + 「最近使用」tag(24) + 间距(8) + 方块行(86.5) + 底部内边距(12)
        assert_eq!(
            h,
            64.0 + 24.0
                + 8.0
                + crate::search_layout::recent_tile_size(&m)
                + m.padding_bottom
                + m.padding_h
        );
    }

    #[test]
    fn only_recent_keeps_bottom_padding() {
        let mut s = state();
        s.recent = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action.v1.run"),
            title: "Demo".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1,
        }];
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        assert_eq!(
            h,
            m.input_height
                + crate::search_layout::recent_section_height(1, &m)
                + m.padding_bottom
                + m.padding_h
        );
    }

    #[test]
    fn results_are_laid_out_as_grid_rows() {
        let mut s = state();
        s.panel.routes = (0..23)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let metrics = Metrics::default();
        let (_, h) = desired_size(&s, &metrics);
        // 23 条按最多 8 列排成 3 行；方块边长按 800 宽与 12px 列间距反算为 86.5。
        let columns = crate::search_layout::MAX_GRID_COLUMNS;
        let tile = crate::search_layout::grid_tile_size(&metrics, columns);
        let expected =
            64.0 + 8.0 + 32.0 + (3.0 * tile + 2.0 * metrics.row_gap) + 12.0 + metrics.padding_h;
        assert!((h - expected).abs() < 0.001);
    }

    #[test]
    fn search_viewport_limit_clamps_window_height() {
        let mut s = state();
        s.panel.routes = (0..200)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let (_, h) = desired_size_with_limit(&s, &Metrics::default(), Some(300.0));
        assert_eq!(h, 300.0);
    }

    #[test]
    fn surface_display_reads_injected_params() {
        let mut panel = PanelState::new();
        let mut params = std::collections::BTreeMap::new();
        params.insert("__flick.plugin_name".to_string(), "Clipboard".to_string());
        params.insert("__flick.plugin_icon".to_string(), "<svg/>".to_string());
        panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "flick.plugin.page".into(),
                session_id: flick_domain::SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: 1,
                    title: None,
                    body: vec![],
                },
                needs_search: true,
                plugin_id: Some("demo".into()),
                params,
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            true,
            Instant::now(),
        );
        assert_eq!(
            surface_display(&panel),
            Some(("Clipboard".to_string(), Some("<svg/>".to_string())))
        );
    }

    #[test]
    fn plugin_icon_bytes_accepts_inline_svg() {
        assert_eq!(
            plugin_icon_bytes("<svg xmlns=\"x\"></svg>").map(|b| b.to_vec()),
            Some(b"<svg xmlns=\"x\"></svg>".to_vec())
        );
    }

    #[test]
    fn plugin_icon_bytes_rejects_missing_file() {
        assert!(plugin_icon_bytes("does/not/exist.svg").is_none());
    }

    #[test]
    fn plugin_icon_bytes_rejects_non_svg_bytes() {
        // 图标路径只支持 SVG；PNG 等二进制数据必须被过滤，避免 SVG 渲染器报错。
        assert!(!is_svg_bytes(b"\x89PNG\r\n\x1a\n"));
        assert!(is_svg_bytes(b"<svg xmlns=\"x\"></svg>"));
        assert!(is_svg_bytes(b"\xef\xbb\xbf<svg></svg>"));
    }

    #[test]
    fn theme_and_result_limit_events_update_state() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ThemeChanged {
            theme: flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Light),
        }));
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Light);
        s.update(UiEvent::Host(HostToUi::ResultLimitChanged { limit: 3 }));
        assert_eq!(s.panel.result_limit(), 3);
    }

    #[test]
    fn empty_panel_is_input_only_height() {
        let s = state();
        let (w, h) = desired_size(&s, &Metrics::default());
        assert_eq!(w, PANEL_WIDTH);
        assert_eq!(h, 64.0 + Metrics::default().padding_h * 2.0);
    }

    #[test]
    fn attachment_row_adds_height() {
        use flick_domain::{FileInput, InputSource};

        let mut s = state();
        let file = FileInput {
            uri: "file:///tmp/a.txt".into(),
            display_name: "a.txt".into(),
            extension: Some("txt".into()),
            is_dir: false,
            mime: Some("text/plain".into()),
        };
        s.panel.input = SearchInputSnapshot::files(vec![file], InputSource::Paste);
        let (_, h) = desired_size(&s, &Metrics::default());
        assert_eq!(
            h,
            64.0 + ATTACHMENT_ROW_HEIGHT
                + Metrics::default().padding_bottom
                + Metrics::default().padding_h
        );
    }

    #[test]
    fn image_attachment_uses_preview_height() {
        use flick_domain::{ImageData, InputSource};

        let mut s = state();
        s.panel.input = SearchInputSnapshot::clipboard_image(
            ImageData {
                mime: "image/png".into(),
                bytes: vec![1, 2, 3],
            },
            InputSource::ClipboardRecent,
        );
        let (_, h) = desired_size(&s, &Metrics::default());
        assert_eq!(
            h,
            64.0 + ATTACHMENT_IMAGE_HEIGHT
                + Metrics::default().padding_bottom
                + Metrics::default().padding_h
        );
    }

    #[test]
    fn desired_size_clamps_to_max_height() {
        let mut s = state();
        s.panel.routes = (0..200)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let (_w, h) = desired_size(&s, &Metrics::default());
        assert_eq!(h, Metrics::default().panel_max_height);
    }

    #[test]
    fn toggle_theme_flips() {
        let mut s = state();
        s.update(UiEvent::ToggleTheme);
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Light);
        s.update(UiEvent::ToggleTheme);
        assert_eq!(s.theme.mode, flick_domain::ThemeMode::Dark);
    }

    #[test]
    fn escape_sends_search_panel_closed() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        let effects = s.update(UiEvent::EscapePressed);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::SearchPanelClosed)))
        );
    }

    /// 托盘「设置」：面板出现并直接落在偏好设置页，且请求一次快照。
    #[test]
    fn host_show_home_opens_requested_page() {
        let mut s = state();
        let effects = s.update(UiEvent::Host(HostToUi::ShowHome {
            tab: flick_domain::HomeTab::Preferences,
        }));
        assert_eq!(s.view, PanelView::Home);
        assert_eq!(s.home.page, HomePage::Preferences);
        assert!(s.panel.visible);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::HomeRequest { .. })))
        );
    }

    /// 已在同一页时重复打开不再重复请求快照。
    #[test]
    fn host_show_home_is_idempotent_for_same_page() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ShowHome {
            tab: flick_domain::HomeTab::Overview,
        }));
        let effects = s.update(UiEvent::Host(HostToUi::ShowHome {
            tab: flick_domain::HomeTab::Overview,
        }));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::HomeRequest { .. })))
        );
    }

    #[test]
    fn obsolete_debounce_does_not_send_query() {
        let mut s = state();
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        s.update(UiEvent::InputChanged("ec".into()));
        let obsolete = s.panel.debounce_revision();
        s.update(UiEvent::InputChanged("echo".into()));

        let a = s.update(UiEvent::DebounceElapsed { revision: obsolete });
        assert!(
            !a.iter()
                .any(|e| matches!(e, Effect::Send(UiToHost::QueryChanged { .. })))
        );

        let current = s.panel.debounce_revision();
        let b = s.update(UiEvent::DebounceElapsed { revision: current });
        assert!(b.iter().any(|e| matches!(
            e,
            Effect::Send(UiToHost::QueryChanged { input, .. }) if input.text == "echo"
        )));
    }

    #[test]
    fn active_surface_none_without_outcome() {
        let s = state();
        assert!(active_surface(&s.panel).is_none());
    }

    #[test]
    fn desired_size_uses_surface_estimate() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: flick_domain::SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: 1,
                    title: None,
                    body: vec![SurfaceNode::Heading {
                        id: None,
                        text: "系统信息".into(),
                    }],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        assert!(active_surface(&s.panel).is_some());
        // `needs_search=false`：主搜索框隐藏，高度不再包含 input_height。
        let (_w, h) = desired_size(&s, &Metrics::default());
        assert!(h > 0.0 && h <= Metrics::default().panel_max_height);
    }

    /// 构造一个 `needs_search` 可选的 Surface 打开结果。
    fn surface_open(needs_search: bool) -> flick_domain::SurfaceOpen {
        flick_domain::SurfaceOpen {
            surface_id: "info".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            content: SurfaceContent {
                schema_version: SURFACE_SCHEMA_VERSION,
                title: None,
                body: vec![SurfaceNode::Heading {
                    id: None,
                    text: "系统信息".into(),
                }],
            },
            needs_search,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
        }
    }

    /// 直接进入 Surface 会话（`restore_surface` 会记录 `surface_search`）。
    fn open_surface(s: &mut AppState, needs_search: bool) {
        s.panel.restore_surface(
            surface_open(needs_search),
            String::new(),
            needs_search,
            Instant::now(),
        );
    }

    /// 统一搜索框之后：`needs_search=false` 的 Surface 仍然占一行输入高度。
    #[test]
    fn surface_without_search_keeps_input_height() {
        let mut s = state();
        s.panel.visible = true;
        open_surface(&mut s, false);
        let shown = desired_size(&s, &Metrics::default()).1;
        open_surface(&mut s, true);
        let searchable = desired_size(&s, &Metrics::default()).1;
        assert_eq!(
            shown, searchable,
            "input row height must not depend on needs_search"
        );
    }

    /// 主页视图不画搜索框，高度固定为面板最大高度。
    #[test]
    fn home_view_uses_home_height() {
        let mut s = state();
        s.panel.visible = true;
        s.view = PanelView::Home;
        let metrics = Metrics::default();
        let (width, height) = desired_size(&s, &metrics);
        assert_eq!(width, metrics.width);
        assert_eq!(height, metrics.panel_max_height);
    }

    /// 点搜索图标进入主页并发一次请求；查询非空时也进入（先清空输入）。
    #[test]
    fn open_home_clears_query_and_requests_snapshot() {
        let mut s = state();
        s.panel.visible = true;
        s.panel.query = "git".into();
        let effects = s.update(UiEvent::OpenHome);
        assert_eq!(s.view, PanelView::Home);
        assert_eq!(s.panel.query, "");
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(UiToHost::HomeRequest { request_id: 1 })]
        ));
    }

    /// 从主页返回后，迟到的 `RecentUsed` 事件不得重新填满最近使用。
    #[test]
    fn recent_used_after_home_is_suppressed() {
        let mut s = state();
        s.panel.visible = true;
        s.update(UiEvent::OpenHome);
        s.update(UiEvent::BackToSearch);
        s.update(UiEvent::Host(HostToUi::RecentUsed {
            items: vec![test_recent_entry()],
        }));
        assert!(s.recent.is_empty());
    }

    /// 用户重新开始输入后，最近使用抑制解除。
    #[test]
    fn input_clears_recent_suppression() {
        let mut s = state();
        s.panel.visible = true;
        s.update(UiEvent::OpenHome);
        s.update(UiEvent::InputChanged("git".into()));
        s.update(UiEvent::Host(HostToUi::RecentUsed {
            items: vec![test_recent_entry()],
        }));
        assert_eq!(s.recent.len(), 1);
    }

    /// 面板重新打开后，最近使用抑制解除。
    #[test]
    fn show_panel_clears_recent_suppression() {
        let mut s = state();
        s.panel.visible = true;
        s.update(UiEvent::OpenHome);
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        s.update(UiEvent::Host(HostToUi::RecentUsed {
            items: vec![test_recent_entry()],
        }));
        assert_eq!(s.recent.len(), 1);
    }

    /// 主页条目执行后必须登记 `active_invocation`，否则完成结果会被
    /// presenter 的「过期调用」守卫丢弃（主页没有查询代次，只能靠这里登记）。
    #[test]
    fn home_action_records_active_invocation() {
        let mut s = state();
        s.panel.visible = true;
        s.view = PanelView::Home;
        let effects = s.update(UiEvent::InvokeHomeAction(ActionId::from_static(
            "demo.action",
        )));
        let [
            Effect::Send(UiToHost::InvokeAction {
                invocation_id,
                action_id,
                ..
            }),
        ] = effects.as_slice()
        else {
            panic!("expected InvokeAction, got {effects:?}");
        };
        assert_eq!(action_id.as_str(), "demo.action");
        assert_eq!(s.panel.active_invocation, Some(*invocation_id));
    }

    /// 主页执行动作后，完成结果要回到搜索视图，Surface 才能被看见。
    #[test]
    fn home_action_completion_returns_to_search() {
        let mut s = state();
        s.panel.visible = true;
        s.view = PanelView::Home;
        let effects = s.update(UiEvent::InvokeHomeAction(ActionId::from_static(
            "demo.action",
        )));
        let [Effect::Send(UiToHost::InvokeAction { .. })] = effects.as_slice() else {
            panic!("expected InvokeAction");
        };
        s.update(UiEvent::Host(HostToUi::SurfaceOpened {
            from_session_id: None,
            surface_id: "info".into(),
            open: surface_open(true),
        }));
        assert_eq!(s.view, PanelView::Search);
        assert!(active_surface(&s.panel).is_some());
    }

    /// 主页里按 Enter 不能执行搜索页残留的结果（否则会看不见地触发动作）。
    #[test]
    fn home_view_ignores_submit() {
        let mut s = state();
        s.panel.visible = true;
        s.panel.routes = vec![flick_search::project_route_item(&RouteItem::action(
            ActionId::new("demo.action").unwrap(),
            "Demo",
            1.0,
        ))];
        s.panel.selection.set_total(1);
        s.view = PanelView::Home;
        assert!(s.update(UiEvent::Submitted).is_empty());
        assert!(s.panel.active_invocation.is_none());
    }

    /// Esc 在主页先回搜索页，再按一次才隐藏面板。
    #[test]
    fn escape_returns_from_home_before_hiding() {
        let mut s = state();
        s.panel.visible = true;
        s.view = PanelView::Home;
        assert!(s.update(UiEvent::EscapePressed).is_empty());
        assert_eq!(s.view, PanelView::Search);

        let effects = s.update(UiEvent::EscapePressed);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(UiToHost::SearchPanelClosed)]
        ));
        assert!(!s.panel.visible);
    }

    /// 过期 request_id 的快照被丢弃。
    #[test]
    fn stale_home_snapshot_is_dropped() {
        let mut s = state();
        s.home.request_id = 5;
        let effects = s.update(UiEvent::Host(HostToUi::HomeSnapshot {
            request_id: 4,
            snapshot: Default::default(),
        }));
        assert!(effects.is_empty());
        assert!(s.home.snapshot.is_none());

        s.update(UiEvent::Host(HostToUi::HomeSnapshot {
            request_id: 5,
            snapshot: Default::default(),
        }));
        assert!(s.home.snapshot.is_some());
    }

    /// 设置变更触发带节流的重拉。
    #[test]
    fn settings_changed_schedules_throttled_refresh() {
        let mut s = state();
        s.view = PanelView::Home;
        let effects = s.update(UiEvent::Host(HostToUi::SettingsChanged {
            namespace: "core".into(),
        }));
        assert!(matches!(effects.as_slice(), [Effect::HomeRefresh { .. }]));
    }

    /// 不可搜索的 Surface 判定。
    #[test]
    fn search_disabled_only_for_non_searchable_surface() {
        let mut s = state();
        assert!(!search_disabled(&s));
        open_surface(&mut s, false);
        assert!(search_disabled(&s));
        open_surface(&mut s, true);
        assert!(!search_disabled(&s));
    }

    #[test]
    fn active_surface_some_with_title_only() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: flick_domain::SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: SURFACE_SCHEMA_VERSION,
                    title: Some("系统信息".into()),
                    body: vec![],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        // 仅有标题、body 为空的 Surface 也应可渲染。
        assert!(active_surface(&s.panel).is_some());
    }

    #[test]
    fn detach_effect_only_with_surface() {
        let mut s = state();
        // 无 Surface：不产出 Detach。
        let none = s.update(UiEvent::DetachRequested);
        assert!(!none.iter().any(|e| matches!(e, Effect::Detach(_))));

        // 有 Surface：产出一个 Detach，内容与会话一致。
        let content = SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: Some("系统信息".into()),
            body: vec![SurfaceNode::Heading {
                id: None,
                text: "系统信息".into(),
            }],
        };
        let session_id = SurfaceSessionId::new();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id,
                content: content.clone(),
                needs_search: true,
                search_placeholder: Some("搜索插件…".into()),
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
            },
            String::new(),
            true,
            Instant::now(),
        );
        let effects = s.update(UiEvent::DetachRequested);
        let payload = effects
            .iter()
            .find_map(|e| match e {
                Effect::Detach(p) => Some(p),
                _ => None,
            })
            .expect("should produce Effect::Detach");
        assert_eq!(payload.content, content);
        assert_eq!(payload.session_id, Some(session_id));
        assert!(payload.needs_search);
        assert_eq!(payload.search_placeholder.as_deref(), Some("搜索插件…"));
    }

    #[test]
    fn detach_payload_carries_surface_identity() {
        let payload = DetachPayload {
            session_id: None,
            content: SurfaceContent {
                schema_version: SURFACE_SCHEMA_VERSION,
                title: None,
                body: Vec::new(),
            },
            needs_search: false,
            search_placeholder: None,
            plugin_id: Some("demo".into()),
            surface_id: "page".into(),
            params: Default::default(),
            from_plugin_id: None,
            from_surface_id: None,
        };
        assert_eq!(payload.surface_id, "page");
        assert_eq!(payload.plugin_id.as_deref(), Some("demo"));
    }

    #[test]
    fn active_surface_none_with_empty_body() {
        let mut s = state();
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "info".into(),
                session_id: flick_domain::SurfaceSessionId::new(),
                content: SurfaceContent {
                    schema_version: SURFACE_SCHEMA_VERSION,
                    title: None,
                    body: vec![],
                },
                needs_search: false,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            false,
            Instant::now(),
        );
        assert!(active_surface(&s.panel).is_none());
    }

    fn surface_with_text(text: &str) -> SurfaceContent {
        SurfaceContent {
            schema_version: SURFACE_SCHEMA_VERSION,
            title: Some("剪贴板".into()),
            body: vec![SurfaceNode::Text {
                id: None,
                text: text.into(),
                muted: false,
            }],
        }
    }

    /// 通过发 Invoke + InvocationCompleted 建立面板 Surface 会话。
    fn enter_surface_session(s: &mut AppState, session: SurfaceSessionId, needs_search: bool) {
        s.update(UiEvent::Host(HostToUi::ShowSearchPanel {
            activation_token: None,
        }));
        s.panel.query = "clipboard".into();
        s.panel.routes = vec![flick_search::project_route_item(&RouteItem::action(
            ActionId::new("demo.builtin.clipboard.show").unwrap(),
            "剪贴板",
            1.0,
        ))];
        s.panel.selection.set_total(1);
        let effects = s.update(UiEvent::Submitted);
        let invocation_id = effects
            .iter()
            .find_map(|e| match e {
                Effect::Send(UiToHost::Invoke { invocation_id, .. }) => Some(*invocation_id),
                _ => None,
            })
            .expect("submit should invoke");
        let _ = invocation_id;
        s.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "clipboard".into(),
                session_id: session,
                content: surface_with_text("old"),
                needs_search,
                plugin_id: None,
                params: std::collections::BTreeMap::new(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
            },
            String::new(),
            needs_search,
            Instant::now(),
        );
    }

    #[test]
    fn surface_updated_for_panel_session_updates_content() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);
        assert_eq!(s.panel.surface_session(), Some(session));

        let updated = surface_with_text("new");
        let effects = s.update(UiEvent::Host(HostToUi::SurfaceUpdated {
            session_id: session,
            content: updated.clone(),
        }));
        assert!(effects.is_empty());
        assert_eq!(active_surface(&s.panel), Some(&updated));
    }

    #[test]
    fn surface_updated_other_session_is_ignored() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, false);
        let before = active_surface(&s.panel).cloned();

        let effects = s.update(UiEvent::Host(HostToUi::SurfaceUpdated {
            session_id: SurfaceSessionId::new(),
            content: surface_with_text("other"),
        }));
        assert!(effects.is_empty());
        assert_eq!(active_surface(&s.panel), before.as_ref());
    }

    #[test]
    fn surface_failed_sets_error_and_input_clears_it() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);

        let effects = s.update(UiEvent::Host(HostToUi::SurfaceFailed {
            session_id: session,
            message: "boom".into(),
        }));
        assert!(effects.is_empty());
        assert_eq!(s.surface_error(), Some("boom"));

        s.update(UiEvent::InputChanged("next".into()));
        assert_eq!(s.surface_error(), None);
    }

    #[test]
    fn surface_failed_other_session_is_ignored() {
        let mut s = state();
        let session = SurfaceSessionId::new();
        enter_surface_session(&mut s, session, true);

        s.update(UiEvent::Host(HostToUi::SurfaceFailed {
            session_id: SurfaceSessionId::new(),
            message: "ignored".into(),
        }));
        assert_eq!(s.surface_error(), None);
    }

    #[test]
    fn captured_snapshot_dispatches_input_captured_event() {
        use flick_domain::{FileInput, InputSource};

        let mut s = state();
        let file = FileInput {
            uri: "file:///tmp/a.png".into(),
            display_name: "a.png".into(),
            extension: Some("png".into()),
            is_dir: false,
            mime: Some("image/png".into()),
        };
        let snapshot = SearchInputSnapshot::files(vec![file], InputSource::Paste);
        let effects = s.update(UiEvent::InputCaptured(snapshot.clone()));

        assert_eq!(s.panel.input, snapshot);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::StartDebounce { .. }))
        );
    }

    /// 最近使用事件整体替换 chip 行数据，且不产生副作用。
    #[test]
    fn recent_used_event_replaces_chip_row() {
        let mut s = state();
        assert!(s.recent.is_empty());
        let first = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.plugin.a"),
            title: "示例 A".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 1_700_000_000,
        }];
        let effects = s.update(UiEvent::Host(HostToUi::RecentUsed { items: first }));
        assert!(effects.is_empty());
        assert_eq!(s.recent.len(), 1);
        // 第二次推送整体替换，不做追加。
        let second = vec![
            flick_domain::RecentEntry {
                action_id: ActionId::from_static("demo.plugin.b"),
                title: "示例 B".into(),
                plugin_id: "demo.plugin".into(),
                plugin_name: "Demo".into(),
                plugin_icon: None,
                used_at_secs: 1_700_000_100,
            },
            flick_domain::RecentEntry {
                action_id: ActionId::from_static("demo.plugin.c"),
                title: "示例 C".into(),
                plugin_id: "demo.plugin".into(),
                plugin_name: "Demo".into(),
                plugin_icon: None,
                used_at_secs: 1_700_000_050,
            },
        ];
        s.update(UiEvent::Host(HostToUi::RecentUsed { items: second }));
        assert_eq!(s.recent.len(), 2);
        assert_eq!(s.recent[0].action_id.as_str(), "demo.plugin.b");
    }

    /// 开关与自动粘贴窗口事件只改状态，不产生副作用。
    #[test]
    fn shell_config_events_update_state() {
        let mut s = state();
        let effects = s.update(UiEvent::Host(HostToUi::ShowRecentChanged {
            enabled: false,
        }));
        assert!(effects.is_empty());
        assert!(!s.show_recent);
        s.update(UiEvent::Host(HostToUi::AutoPasteChanged {
            window: Duration::ZERO,
        }));
        assert!(s.autopaste.is_zero());
        s.update(UiEvent::Host(HostToUi::AutoClearChanged {
            window: Duration::from_secs(30),
        }));
        assert_eq!(s.panel.autoclear(), Duration::from_secs(30));
    }
    #[test]
    fn close_surface_closes_every_session_and_returns_to_search() {
        let mut state = state();
        state
            .panel
            .restore_surface(surface_open(false), String::new(), false, Instant::now());
        let first = state.panel.surface_session().expect("initial session");
        state.push_surface_frame(first, surface_open(false));
        let second = state.panel.surface_session().expect("second session");
        state.push_surface_frame(second, surface_open(false));
        assert_eq!(state.surface_stack.len(), 2);

        let effects = state.update(UiEvent::CloseSurface);
        let closed: Vec<_> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Send(UiToHost::SurfaceClosed { session_id }) => Some(*session_id),
                _ => None,
            })
            .collect();
        assert_eq!(closed.len(), 3, "两个返回栈帧 + 当前 Surface");
        assert!(state.surface_stack.is_empty());
        assert_eq!(state.panel.surface_session(), None);
    }
}
