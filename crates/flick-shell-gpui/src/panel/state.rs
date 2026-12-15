use crate::panel::{DetachPayload, SurfaceFrameInfo, plugin_icon_bytes};
use crate::panel::{Effect, UiEvent};
use flick_application::{PanelAction, PanelEvent, PanelState};
use flick_domain::plugin_data::PluginDataStore;
use flick_domain::{ActionOutcome, HostToUi, SurfaceEvent, UiToHost};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 面板状态 + 主题 + 当前视图。
pub struct AppState {
    pub panel: PanelState,
    /// 当前完整主题快照。
    pub theme: flick_domain::theme::ThemeSnapshot,
    /// 最近一次 Surface 交互失败的错误消息（面板会话内展示）。
    pub surface_error: Option<String>,
    /// 是否显示「最近使用」一行（`core.search.show_recent`）。
    pub show_recent: bool,
    /// 自动粘贴窗口（`core.search.autopaste_secs`）；`Duration::ZERO` 表示关闭。
    pub auto_paste: Duration,
    /// 最近使用列表（由 `HostToUi::RecentUsed` 覆盖）。
    pub recent: Vec<flick_domain::RecentEntry>,
    /// 插件图标字节缓存，键为 manifest.icon 的原始字符串。
    pub icon_cache: HashMap<String, Option<Arc<[u8]>>>,
    /// 插件私有数据存储；由 daemon 注入，独立 demo 为 None。
    pub plugin_data: Option<Arc<dyn PluginDataStore>>,
    /// Surface 导航返回栈；栈顶是当前 Surface 的上一帧。
    pub surface_stack: Vec<SurfaceFrameInfo>,
    /// 插件运行时请求的面板几何 `(会话, 位置, 尺寸)`。
    ///
    /// 与注册期的尺寸声明并存：会话匹配时以此为准（插件按自身内容
    /// 计算出的几何），会话一变就自动失效——返回搜索框时因此天然恢复默认。
    /// 位置与尺寸各自可为 `None`，表示「该项沿用默认值」。
    pub surface_geometry: Option<(
        flick_domain::SurfaceSessionId,
        Option<(f32, f32)>,
        Option<(f32, f32)>,
    )>,
}

impl AppState {
    pub fn new(theme: flick_domain::theme::ThemeSnapshot) -> Self {
        Self {
            panel: PanelState::new(),
            theme,
            surface_error: None,
            show_recent: true,
            auto_paste: Duration::from_secs(6),
            recent: Vec::new(),
            icon_cache: HashMap::new(),
            plugin_data: None,
            surface_stack: Vec::new(),
            surface_geometry: None,
        }
    }

    /// 绑定插件数据存储，返回自身以便链式构造。
    pub fn with_plugin_data(mut self, data: Option<Arc<dyn PluginDataStore>>) -> Self {
        self.plugin_data = data;
        self
    }

    /// 当前面板的 Surface 交互错误消息（若有）。
    pub fn surface_error(&self) -> Option<&str> {
        self.surface_error.as_deref()
    }

    /// 记录插件运行时请求的几何：位置与尺寸各自可为 `None`（沿用默认）。
    ///
    /// 值相同时不改动也不通知，避免 `render` 期间的重复请求引发无谓重排。
    pub fn set_surface_geometry(
        &mut self,
        position: Option<(f32, f32)>,
        size: Option<(f32, f32)>,
    ) -> bool {
        let Some(session) = self.panel.surface_session() else {
            return false;
        };
        let next = (session, position, size);
        if self.surface_geometry == Some(next) {
            return false;
        }
        self.surface_geometry = Some(next);
        true
    }

    /// 当前 Surface 会话的运行态尺寸（会话不匹配时视为没有）。
    pub fn current_surface_size(&self) -> Option<(f32, f32)> {
        let session = self.panel.surface_session()?;
        match self.surface_geometry {
            Some((recorded, _, Some(size))) if recorded == session => Some(size),
            _ => None,
        }
    }

    /// 当前 Surface 会话的运行态位置（会话不匹配时视为没有）。
    pub fn current_surface_position(&self) -> Option<(f32, f32)> {
        let session = self.panel.surface_session()?;
        match self.surface_geometry {
            Some((recorded, Some(position), _)) if recorded == session => Some(position),
            _ => None,
        }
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
        match event {
            // 主页入口只负责发「打开主页窗口」效果，真正的窗口由应用泵创建。
            UiEvent::OpenHome => vec![Effect::OpenHome(flick_domain::HomeTab::Overview)],
            UiEvent::ToggleTheme => {
                self.theme = self.theme.toggled();
                Vec::new()
            }
            UiEvent::Host(HostToUi::Shutdown) => vec![Effect::Quit],
            UiEvent::Host(host) => {
                let panel_event = match host {
                    HostToUi::ShowSearchPanel { activation_token } => {
                        self.surface_error = None;
                        PanelEvent::Show { activation_token }
                    }
                    // 托盘「主页」「设置」：由应用泵创建独立主页窗口，面板层忽略。
                    HostToUi::ShowHome { .. } => return Vec::new(),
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
                        plugin_icon,
                    } => {
                        // 缓存插件注册图标，供缺参 chip 与 Surface 头部即时渲染。
                        if let Some(icon) = &plugin_icon {
                            self.icon_cache
                                .entry(icon.clone())
                                .or_insert_with(|| plugin_icon_bytes(icon));
                        }
                        if let ActionOutcome::OpenSurface { params, .. } = &outcome {
                            if let Some(icon) = params.get(flick_domain::PLUGIN_ICON_PARAM) {
                                self.icon_cache
                                    .entry(icon.clone())
                                    .or_insert_with(|| plugin_icon_bytes(icon));
                            }
                        }
                        PanelEvent::InvocationCompleted {
                            invocation_id,
                            plugin_icon,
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
                            // 搜索面板直接打开：清空旧栈并统一走 restore_surface。
                            self.surface_stack.clear();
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
                                    return vec![Effect::Send(UiToHost::Surface(
                                        SurfaceEvent::Closed { session_id: child }
                                    ))];
                                }
                            }
                        }
                        return Vec::new();
                    }
                    // 进程外插件的尺寸请求：窗口不归面板管，由应用泵去改。
                    HostToUi::SurfaceResized { .. } => return Vec::new(),
                    // 插件请宿主开它自己的另一个 Surface：开新会话归宿主，泵在
                    // `lib.rs` 里直接转给守护进程，面板层不参与。
                    HostToUi::SelfSurfaceRequested { .. } => return Vec::new(),
                    HostToUi::ActionProgress { stream, update } => {
                        PanelEvent::ActionProgress { stream, update }
                    }
                    HostToUi::RuntimeStatus(status) => PanelEvent::RuntimeStatus(status),
                    // 主题/上限变更由 lib.rs 的窗口泵统一应用；这里仅同步本地状态，
                    // 保证单独驱动 `AppState::update` 时行为一致。
                    HostToUi::ThemeChanged { theme } => {
                        self.theme = theme;
                        return Vec::new();
                    }
                    HostToUi::ThemeImportResult { .. } => return Vec::new(),
                    // 窗口控制按钮风格由 lib.rs 的事件泵直接广播到独立窗。
                    HostToUi::WindowControlsChanged { .. } => return Vec::new(),
                    // 主页窗口事件（快照/设置）：由应用泵路由到独立主页窗口。
                    HostToUi::HomeSnapshot { .. }
                    | HostToUi::HomeSnapshotFailed { .. }
                    | HostToUi::SettingsChanged { .. } => return Vec::new(),
                    HostToUi::ResultLimitChanged { limit } => {
                        self.panel.set_result_limit(limit);
                        return Vec::new();
                    }
                    HostToUi::ShowRecentChanged { enabled } => {
                        self.show_recent = enabled;
                        return Vec::new();
                    }
                    HostToUi::AutoPasteChanged { window } => {
                        self.auto_paste = window;
                        return Vec::new();
                    }
                    HostToUi::AutoClearChanged { window } => {
                        self.panel.set_autoclear(window);
                        return Vec::new();
                    }
                    HostToUi::RecentUsed { items } => {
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
                self.apply_panel_event(PanelEvent::InputChanged(text))
            }
            UiEvent::InputCaptured(snapshot) => {
                self.surface_error = None;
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
                    vec![Effect::Send(UiToHost::Surface(SurfaceEvent::Back {
                        from_session_id: session_id,
                    }))]
                } else {
                    Vec::new()
                }
            }
            UiEvent::ExitSearchMode => {
                // 退出补参会话：输入同时被清空，无需补发查询。
                self.panel.exit_search_mode();
                Vec::new()
            }
            UiEvent::CloseSurface => {
                let mut effects = Vec::new();
                for frame in self.surface_stack.drain(..) {
                    effects.push(Effect::Send(UiToHost::Surface(SurfaceEvent::Closed {
                        session_id: frame.session_id,
                    })));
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
                    let session_id = self.panel.surface_session().or(Some(open.session_id));
                    if let Some(session_id) = session_id {
                        return vec![Effect::Detach(DetachPayload {
                            session_id: Some(session_id),
                            needs_search: open.needs_search,
                            search_placeholder: open.search_placeholder.clone(),
                            plugin_id: open.plugin_id.clone(),
                            surface_id: open.surface_id.clone(),
                            params: open.params.clone(),
                            from_plugin_id: open.from_plugin_id.clone(),
                            from_surface_id: open.from_surface_id.clone(),
                            geometry: open.geometry,
                            footer: open.footer,
                        })];
                    }
                }
                Vec::new()
            }
        }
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

/// 当前搜索框是否应处于禁用态（Surface 明确声明不需要搜索时）。
///
/// 统一搜索框之后输入框始终占位，只在不可搜索的 Surface 上禁用。
pub fn search_disabled(state: &AppState) -> bool {
    match state.panel.opened_surface() {
        Some(_) => !state.panel.surface_search(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        AppState::new(flick_domain::theme::ThemeSnapshot::builtin(
            flick_domain::ThemeMode::Dark,
        ))
    }

    /// 构造一个 `needs_search` 可选的 Surface 打开结果。
    fn surface_open(needs_search: bool) -> flick_domain::SurfaceOpen {
        flick_domain::SurfaceOpen {
            surface_id: "info".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            needs_search,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: None,
            rendered_by_plugin: false,
            geometry: None,
            footer: false,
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
                Effect::Send(UiToHost::Surface(SurfaceEvent::Closed { session_id })) => {
                    Some(*session_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(closed.len(), 3, "两个返回栈帧 + 当前 Surface");
        assert!(state.surface_stack.is_empty());
        assert_eq!(state.panel.surface_session(), None);
    }

    #[test]
    fn push_surface_frame_keeps_previous_surface_for_back() {
        let mut state = crate::panel::tests::state();
        let from = flick_domain::SurfaceSessionId::new();
        state.panel.restore_surface(
            flick_domain::SurfaceOpen {
                surface_id: "first".into(),
                session_id: from,
                needs_search: false,
                plugin_id: Some("demo".into()),
                params: Default::default(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
                rendered_by_plugin: false,
                geometry: None,
                footer: false,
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
                needs_search: false,
                plugin_id: Some("demo".into()),
                params: Default::default(),
                from_plugin_id: None,
                from_surface_id: None,
                search_placeholder: None,
                rendered_by_plugin: false,
                geometry: None,
                footer: false,
            },
        );
        assert_eq!(state.surface_stack.len(), 1);
        assert_eq!(state.surface_stack[0].session_id, from);
        assert!(state.pop_surface_frame());
    }
    /// 复现回归：退出（关闭按钮 → CloseSurface）不可搜索 Surface 后，必须把
    /// 进入 Surface 前的搜索状态（含查询文本与结果）恢复回来。
    ///
    /// 关闭不可搜索 Surface 走 `restore_surface` 的恢复分支。曾有的 bug：进入
    /// Surface 时 `restore_surface` 先用 Surface 的初始查询（此处为空串）覆盖了
    /// `self.query`，再抓 `pre_surface` 快照，导致快照里的 query 永远为空；退出
    /// 后查询被恢复成空串，点结果因 `has_input` 守卫不成立而无法执行。
    #[test]
    fn close_surface_restores_query_and_routes() {
        let mut state = state();
        // 面板可见并已有一次搜索的输入与结果。
        state.update(UiEvent::Host(HostToUi::ShowSearchPanel { activation_token: None }));
        state.panel.query = "host".into();
        state.panel.input =
            flick_domain::SearchInputSnapshot::text("host", flick_domain::InputSource::Manual);
        state.panel.routes = vec![flick_domain::SearchResult {
            id: "action:flick.builtin.host.info".into(),
            title: "Host".into(),
            subtitle: None,
            icon: None,
            score: 1.0,
            entry: flick_domain::Entry::action(flick_domain::ActionId::from_static(
                "flick.builtin.host.info",
            )),
            group: None,
            highlight: None,
            facet: None,
            source: None,
            group_kind: flick_domain::ResultGroupKind::InputType,
        }];
        state.panel.selection.set_total(1);

        // 进入不可搜索 Surface（内部会抓 pre_surface 快照并清空当前结果）。
        open_surface(&mut state, false);
        assert!(
            state.panel.query.is_empty(),
            "进入 Surface 后搜索框应为空"
        );

        // 用户点左上角关闭按钮退出 Surface。
        let _ = state.update(UiEvent::CloseSurface);

        // 退回到搜索界面时，查询与结果都必须恢复，否则点击结果无效。
        assert_eq!(state.panel.query, "host", "退出 Surface 后应恢复原查询");
        assert_eq!(state.panel.routes.len(), 1, "退出 Surface 后应恢复原结果");
    }

}
