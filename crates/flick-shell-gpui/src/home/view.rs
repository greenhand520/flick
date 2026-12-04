//! 主页窗口视图骨架：通道、主题、窗口控制；布局在 `home::{window_view, shell_view, …}`。

use std::time::Instant;

use gpui_kit::component::input::InputState;
use gpui_kit::{AppContext, Context, Entity, FocusHandle, IntoElement, Render, Subscription, Window};
use flick_domain::{HomeTab, InvocationId, UiToHost, WindowControlStyle};

use super::state::{HomeEffect, HomeEvent, HomeWindowState};
use crate::view::CloseHomeWindow;
use crate::window_controls::WindowControlKind;

/// 主页窗口视图：持有纯状态、主题与对宿主的通道。
///
/// 渲染逻辑分布在 `home::window_view`、`home::shell_view` 与各页面模块的
/// `impl HomeWindowView` 块中；本文件只提供骨架与事件入口。
pub(crate) struct HomeWindowView {
    /// 纯状态（页面、快照、调用追踪等）。
    pub(crate) state: HomeWindowState,
    /// 主题度量。
    pub(crate) metrics: crate::theme::Metrics,
    /// 当前主题快照。
    pub(crate) theme: flick_domain::theme::ThemeSnapshot,
    /// 发送协议消息给宿主的通道。
    pub(crate) host_tx: tokio::sync::mpsc::UnboundedSender<UiToHost>,
    /// 把「主页发起的调用 id」上报给应用泵，用于把完成结果路由回主页。
    pub(crate) home_active_tx: tokio::sync::mpsc::UnboundedSender<InvocationId>,
    /// 请求关闭主页窗口的通道。
    pub(crate) home_close_tx: tokio::sync::mpsc::UnboundedSender<()>,
    pub(crate) home_inputs: std::collections::HashMap<String, Entity<InputState>>,
    /// 设置页控件订阅。
    pub(crate) _subscriptions: Vec<Subscription>,
    /// 补参输入框；`pending_input` 出现时挂在补参卡上。
    pub(crate) needs_input: Entity<InputState>,
    /// 正在采集快捷键的设置键。
    pub(crate) capturing_accelerator: Option<flick_domain::SettingKey>,
    /// 窗口焦点句柄。
    pub(crate) focus_handle: FocusHandle,
    /// 窗口控制按钮风格；`Auto` 由 `window_controls::icon_set` 解析。
    pub(crate) window_controls: WindowControlStyle,
    pub(crate) control_hover: Option<WindowControlKind>,
}

impl HomeWindowView {
    /// 创建视图；按页签重置状态并立即请求一次快照。
    pub(crate) fn new(
        host_tx: tokio::sync::mpsc::UnboundedSender<UiToHost>,
        home_active_tx: tokio::sync::mpsc::UnboundedSender<InvocationId>,
        home_close_tx: tokio::sync::mpsc::UnboundedSender<()>,
        tab: HomeTab,
        theme: flick_domain::theme::ThemeSnapshot,
        window_controls: WindowControlStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let metrics = crate::theme::resolve(&theme).1;
        let mut this = Self {
            state: HomeWindowState::new(tab),
            metrics,
            theme,
            host_tx,
            home_active_tx,
            home_close_tx,
            home_inputs: std::collections::HashMap::new(),
            needs_input: cx.new(|cx| InputState::new(window, cx)),
            _subscriptions: Vec::new(),
            capturing_accelerator: None,
            window_controls,
            control_hover: None,
            focus_handle,
        };
        this.dispatch_home(HomeEvent::Open(tab), window, cx);
        // 窗口创建即聚焦，保证键盘输入直达主页。
        window.focus(&this.focus_handle, cx);
        this
    }

    /// 处理一条主页事件：先更新纯状态，再执行产出的效果。
    pub(crate) fn dispatch_home(
        &mut self,
        event: HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effects = self.state.update(event, Instant::now());
        for effect in &effects {
            match effect {
                HomeEffect::Send(message) => {
                    // 主页发起的调用 id 上报给泵，让完成结果能路由回本窗口。
                    if let UiToHost::InvokeAction { invocation_id, .. } = message {
                        let _ = self.home_active_tx.send(*invocation_id);
                    }
                    let _ = self.host_tx.send(message.clone());
                }
            }
        }
        cx.notify();
        // 补参提示刚出现时写入预填文本；已聚焦或已有内容时不覆盖。
        if let Some(prompt) = self.state.pending_input.clone() {
            self.needs_input.update(cx, |input, cx| {
                let current = input.value().to_string();
                if current.is_empty() || current == prompt.prefill {
                    input.set_value(prompt.prefill.clone(), window, cx);
                }
            });
        }
    }
    pub(crate) fn on_close_home(
        &mut self,
        _: &CloseHomeWindow,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let _ = self.home_close_tx.send(());
    }

    /// 主题变化：更新快照与度量，并同步 gpui-kit 组件全局主题。
    pub(crate) fn set_theme(
        &mut self,
        theme: flick_domain::theme::ThemeSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme = theme;
        let (_, metrics) = crate::theme::resolve(&self.theme);
        self.metrics = metrics;
        crate::theme::apply_component_theme(&self.theme, Some(window), cx);
        cx.notify();
    }

    /// 设置变更广播：更新窗口控制按钮风格并重绘。
    pub(crate) fn set_window_controls(
        &mut self,
        style: WindowControlStyle,
        cx: &mut Context<Self>,
    ) {
        self.window_controls = style;
        cx.notify();
    }

    /// 鼠标进入/离开某个窗口控制按钮时更新 hover 状态。
    pub(crate) fn set_control_hover(
        &mut self,
        kind: WindowControlKind,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let next = hovered.then_some(kind);
        if self.control_hover != next {
            self.control_hover = next;
            cx.notify();
        }
    }
}

impl Render for HomeWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ui, _) = crate::theme::resolve(&self.theme);
        self.render_home_window_root(window, &ui, cx)
    }
}

