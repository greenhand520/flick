//! 面板内嵌 Surface：创建并复用共享 Surface 视图。
//!
//! 面板里的 Surface 内容与「拉出去」的独立窗口是**同一份视图代码**
//! （`flick_plugin_ui_gpui::DetachedSurfaceView`），这里只做三件事：
//!
//! 1. 按会话缓存那个实体（会话切换即丢弃）；
//! 2. 首次显示时用当前的主题、（若插件声明了）底栏开关把它建出来；
//! 3. 把面板的搜索框事件转发给它。
//!
//! 视图自身负责插件原生树的创建/释放、搜索框的接管、底栏三格的写回与重绘，
//! 宿主这边不再有第二套。

use super::PanelView;
use flick_domain::UiToHost;
use flick_plugin::surface_event::SurfaceEvent;
use flick_plugin_ui_gpui::SurfaceSearchEvent;
use gpui_kit::{AppContext as _, Context, Entity};
use std::sync::Arc;

use crate::panel::OpenSurfaceView;


/// 判断缓存的原生 Surface 视图是否已过期。
///
/// 过期条件：曾有缓存会话（`cached` 为 `Some`），但当前会话已关闭（`current` 为 `None`）
/// 或切换到了别的 Surface 会话。过期即应释放缓存，避免插件实体树随面板常驻内存。
pub(crate) fn native_slot_is_stale(
    cached: Option<flick_domain::SurfaceSessionId>,
    current: Option<flick_domain::SurfaceSessionId>,
) -> bool {
    matches!(cached, Some(cached) if Some(cached) != current)
}

impl PanelView {
    /// 解析并同步当前 Surface 会话对应的共享视图。
    ///
    /// 返回 `None` 表示面板里没有打开的 Surface（搜索模式）。
    pub(super) fn resolve_native_surface(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<flick_plugin_ui_gpui::DetachedSurfaceView>> {
        let open = self.panel_state.panel.opened_surface()?.clone();
        let session = self.panel_state.panel.surface_session();

        // 缓存过期（Surface 已关闭或切换到别的 Surface）→ 先丢弃旧实体树。
        if native_slot_is_stale(self.open_surface.as_ref().map(|s| s.session_id), session) {
            self.release_native_surface();
        }

        let needs_create = match (&self.open_surface, session) {
            (Some(existing), Some(current)) => existing.session_id != current,
            _ => true,
        };
        if needs_create {
            let Some(session_id) = session else {
                return None;
            };
            let view = self.create_surface_view(&open, session_id, window, cx);
            let search_taken_over =
                self.panel_state.panel.surface_search() && view.read(cx).takes_search();
            self.open_surface = Some(OpenSurfaceView {
                session_id,
                entity: view,
                search_taken_over,
                last_search: String::new(),
            });
            crate::mem_trace("native_surface_created");
        }

        if let Some(surface) = self.open_surface.as_mut() {
            surface.search_taken_over =
                self.panel_state.panel.surface_search() && surface.entity.read(cx).takes_search();
        }
        self.sync_native_search(cx);
        self.open_surface.as_ref().map(|s| s.entity.clone())
    }

    /// 建一个新实体，并把面板的搜索文本先推给它一份。
    ///
    /// 与独立窗口同一条构造路径：插件拿到的是同一个 [`
    /// flick_plugin_protocol::SurfaceHost`] 实现、同一份主题快照，只有外圈换成
    /// [`flick_plugin_ui_gpui::SurfaceChrome::Panel`]（不画顶栏）。
    fn create_surface_view(
        &self,
        open: &flick_domain::SurfaceOpen,
        session_id: flick_domain::SurfaceSessionId,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> Entity<flick_plugin_ui_gpui::DetachedSurfaceView> {
        // 下面这些都要 `move` 进 `cx.new` 的回调，先在借用外面克隆好。
        let host_tx = self.host_tx.clone();
        // 共享视图只认识 `SurfaceEvent`（它同时服务插件进程与独立窗口，不该看见
        // 宿主内部的消息枚举）。往宿主投递时在这里套一层。
        let surface_tx = {
            let host_tx = host_tx.clone();
            let (surface_tx, mut surface_rx) =
                tokio::sync::mpsc::unbounded_channel::<SurfaceEvent>();
            cx.spawn(async move |_, _| {
                while let Some(event) = surface_rx.recv().await {
                    if host_tx.send(UiToHost::Surface(event)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            surface_tx
        };
        // 共享视图的「关闭窗口」回调：内嵌形态下窗口就是面板自己，交给
        // `hide_tx` 走同一套「隐藏即销毁」。句柄照实传，不另造一个。
        let close_tx = self.surface_close_tx.clone();
        let theme = self.panel_state.theme.clone();
        let registry = Arc::clone(&self.native_surfaces);
        let plugin_data = self.panel_state.plugin_data.clone();
        let open = open.clone();
        cx.new(move |cx| {
            flick_plugin_ui_gpui::DetachedSurfaceView::new(
                session_id,
                open.needs_search,
                open.search_placeholder.clone(),
                flick_domain::WindowControlStyle::default(),
                theme.clone(),
                registry.clone(),
                open.plugin_id.clone(),
                open.surface_id.clone(),
                open.params.clone(),
                open.from_plugin_id.clone(),
                open.from_surface_id.clone(),
                close_tx,
                surface_tx,
                plugin_data.clone(),
                open.footer,
                window,
                cx,
            )
            .with_chrome(flick_plugin_ui_gpui::SurfaceChrome::Panel)
        })
    }

    /// 把面板当前查询同步给内嵌 Surface。
    ///
    /// 只在文本真正变化时补投一条 `Changed`；输入框自身回调已经投递过的变化
    /// 不会重复投递（`dispatch_native_search` 会记下已推送的文本）。
    fn sync_native_search(&mut self, cx: &mut Context<Self>) {
        let query = self.panel_state.panel.query.clone();
        if !self.panel_state.panel.surface_search() {
            return;
        }
        if let Some(previous) = self.open_surface.as_ref().map(|s| s.last_search.clone()) {
            if previous == query {
                return;
            }
        }
        self.dispatch_native_search(SurfaceSearchEvent::Changed { text: &query }, cx);
    }

    /// 搜索框向当前 Surface 投递一条事件。
    ///
    /// 只在 Surface 注册了 `search` 回调时投递；返回 `true` 表示插件已接管
    /// 这次输入，调用方应当据此跳过后面的动作搜索 / 提交。
    pub(crate) fn dispatch_native_search(
        &mut self,
        event: SurfaceSearchEvent<'_>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(surface) = self.open_surface.clone() else {
            return false;
        };
        if !surface.entity.update(cx, |view, cx| view.dispatch_search(event, cx)) {
            return false;
        }
        if let SurfaceSearchEvent::Changed { text } | SurfaceSearchEvent::Submitted { text } = event
        {
            if let Some(surface) = self.open_surface.as_mut() {
                surface.last_search = text.to_string();
            }
        }
        true
    }
}
