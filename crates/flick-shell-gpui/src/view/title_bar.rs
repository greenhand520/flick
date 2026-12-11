//! 主页窗口与独立 Surface 窗口共用的标题栏。
//!
//! 一次绘制完整标题栏：**图标（插件图标 / 默认 Flick 图标）+ 标题 + 搜索框（可选）+
//! 最小化 / 最大化 / 关闭**。窗口行为由调用方通过 [`TitleBarActions`] 注入，
//! 未注入的最小化 / 最大化走 gpui 默认行为；按钮悬停态由组件内部持有，
//! 调用方无需再维护任何状态。
//!
//! 用法：
//! ```ignore
//! TitleBar::new("flick-home-titlebar", DETACHED_TITLEBAR_HEIGHT)
//!     .title("主页")
//!     .render(window, TitleBarActions::new(on_close), icon_set, ui, &metrics, cx)
//! ```

use std::rc::Rc;
use std::sync::Arc;

use flick_plugin_ui_gpui::col;
use gpui::Window;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;

use crate::theme::{Metrics, UiTheme};
use crate::window_controls::{WindowControlIconSet, WindowControlKind};

/// 无插件图标时左侧显示的默认图标（应用自身的 Flick 图标）。
const DEFAULT_ICON: &[u8] = include_bytes!("../../assets/flick_icon.svg");

/// 标题栏左侧图标尺寸。
const TITLE_ICON_SIZE: f32 = 24.0;

/// 标题栏图标与标题文字之间的间距（由图标自身的外边距给出）。
const TITLE_ICON_GAP: f32 = 6.0;

/// 标题文字的最大宽度；超出截断。
const TITLE_MAX_WIDTH: f32 = 160.0;

/// 标题栏左侧图标：插件提供的 SVG，保留原始颜色绘制。
///
/// 为 `None` 时绘制编译期内嵌的默认 Flick 图标（`assets/flick_icon.svg`）。
pub(crate) struct TitleIcon {
    bytes: Arc<[u8]>,
}

impl TitleIcon {
    /// 由插件图标字节构造；非 SVG 数据由调用方预先过滤。
    pub(crate) fn plugin(bytes: Arc<[u8]>) -> Self {
        Self { bytes }
    }
}

/// 标题栏中部的搜索框。
pub(crate) enum SearchSlot {
    /// 不显示搜索框，剩余宽度由空白吸收。
    None,
    /// 受控输入框；由调用方持有 `InputState` 并订阅事件。
    Input(Entity<InputState>),
}

/// 窗口控制按钮的回调。
///
/// 只有关闭必须由调用方决定（主页交给泵销毁窗口、独立窗口先通知宿主）；
/// 最小化 / 最大化默认调用 [`Window::minimize_window`] / [`Window::zoom_window`]。
pub(crate) struct TitleBarActions<V: 'static> {
    on_close: Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>,
    on_minimize: Option<Rc<dyn Fn(&mut V, &mut Window)>>,
    on_maximize: Option<Rc<dyn Fn(&mut V, &mut Window)>>,
}

impl<V: 'static> TitleBarActions<V> {
    pub(crate) fn new(on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        Self {
            on_close: Rc::new(on_close),
            on_minimize: None,
            on_maximize: None,
        }
    }

    /// 覆盖最小化行为；不调用则使用窗口默认最小化。
    #[allow(dead_code)]
    pub(crate) fn on_minimize(mut self, f: impl Fn(&mut V, &mut Window) + 'static) -> Self {
        self.on_minimize = Some(Rc::new(f));
        self
    }

    /// 覆盖最大化行为；不调用则使用窗口默认最大化。
    #[allow(dead_code)]
    pub(crate) fn on_maximize(mut self, f: impl Fn(&mut V, &mut Window) + 'static) -> Self {
        self.on_maximize = Some(Rc::new(f));
        self
    }
}

/// 标题栏配置；`render` 消费自身产出完整标题栏元素。
pub(crate) struct TitleBar {
    id: &'static str,
    height: f32,
    icon: Option<TitleIcon>,
    title: Option<SharedString>,
    search: SearchSlot,
    pad_left: f32,
    pad_right: f32,
}

impl TitleBar {
    pub(crate) fn new(id: &'static str, height: f32) -> Self {
        Self {
            id,
            height,
            icon: None,
            title: None,
            search: SearchSlot::None,
            // 与独立窗口面板保持一致：标题栏内容不额外贴边。
            pad_left: super::detached::DETACHED_PAD_V,
            pad_right: super::detached::DETACHED_PAD_V,
        }
    }

    /// 插件图标；不调用（或传 `None`）时左侧显示默认 Flick 图标。
    pub(crate) fn icon(mut self, icon: Option<TitleIcon>) -> Self {
        self.icon = icon;
        self
    }

    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub(crate) fn search(mut self, search: SearchSlot) -> Self {
        self.search = search;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn pad_left(mut self, pad: f32) -> Self {
        self.pad_left = pad;
        self
    }

    #[allow(dead_code)]
    pub(crate) fn pad_right(mut self, pad: f32) -> Self {
        self.pad_right = pad;
        self
    }

    /// 绘制标题栏。
    pub(crate) fn render<V: 'static>(
        self,
        window: &mut Window,
        actions: TitleBarActions<V>,
        icon_set: Option<&'static WindowControlIconSet>,
        ui: &UiTheme,
        metrics: &Metrics,
        cx: &mut Context<V>,
    ) -> AnyElement {
        // 悬停按钮由组件自己记录，避免调用方为纯样式维护状态。
        let hovered: Entity<Option<WindowControlKind>> =
            window.use_keyed_state(self.id, cx, |_, _| None);
        let current = *hovered.read(cx);

        let mut bar = div()
            .id(self.id)
            .h(px(self.height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(4.0))
            .pl(px(self.pad_left))
            .pr(px(self.pad_right))
            // 空白处拖动窗口；子控件各自 stop_propagation。
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());

        // 先取宽度再移动：标题块的 max_w 需要叠加图标宽度与图标间距。
        // 默认图标与插件图标占同样的 24px 盒子，所以这里不再区分两种情况。
        let icon_width = TITLE_ICON_SIZE + TITLE_ICON_GAP;
        bar = bar.child(match &self.icon {
            Some(icon) => div()
                .id("flick-titlebar-icon")
                .w(px(TITLE_ICON_SIZE))
                .h(px(TITLE_ICON_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                // 走 SVG 渲染器而非 `Icon::data`：插件图标可能是彩色的，
                // 蒙版染色会丢掉颜色。
                .child(render_svg(icon.bytes.as_ref(), TITLE_ICON_SIZE))
                .into_any_element(),
            None => div()
                .id("flick-titlebar-default-icon")
                .w(px(TITLE_ICON_SIZE))
                .h(px(TITLE_ICON_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(render_svg(DEFAULT_ICON, TITLE_ICON_SIZE))
                .into_any_element(),
        });
        if let Some(title) = self.title.clone() {
            bar = bar.child(
                div()
                    .id("flick-titlebar-title")
                    // 文字块占满标题栏高度并垂直居中，避免随高度变化而上浮。
                    .h(px(self.height))
                    .flex()
                    .items_center()
                    .flex_none()
                    .max_w(px(TITLE_MAX_WIDTH + icon_width))
                    .truncate()
                    .child(Label::new(title).text_size(px(16.0))),
            );
        }
        bar = bar.child(match &self.search {
            SearchSlot::None => div().flex_1().into_any_element(),
            SearchSlot::Input(input) => div()
                .flex_1()
                .min_w(px(0.0))
                // 输入框自己处理点击，不触发标题栏拖动。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_: &mut V, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    Input::new(input)
                        .appearance(false)
                        .rounded(px(metrics.radius_input))
                        .border_1()
                        .border_color(col(ui.input_border))
                        .bg(col(ui.input_bg))
                        .text_color(col(ui.text))
                        .cleanable(true)
                        .with_size(component::Size::Large)
                        .w_full()
                        .px(px(metrics.padding_h)),
                )
                .into_any_element(),
        });

        bar = bar
            .child(control_button(
                WindowControlKind::Minimize,
                IconName::WindowMinimize,
                icon_set,
                current == Some(WindowControlKind::Minimize),
                ui,
                &hovered,
                press_action(&actions, WindowControlKind::Minimize),
                cx,
            ))
            .child(control_button(
                WindowControlKind::Maximize,
                IconName::WindowMaximize,
                icon_set,
                current == Some(WindowControlKind::Maximize),
                ui,
                &hovered,
                press_action(&actions, WindowControlKind::Maximize),
                cx,
            ))
            .child(control_button(
                WindowControlKind::Close,
                IconName::WindowClose,
                icon_set,
                current == Some(WindowControlKind::Close),
                ui,
                &hovered,
                press_action(&actions, WindowControlKind::Close),
                cx,
            ));
        bar.into_any_element()
    }
}

/// 解析按钮点击行为：关闭始终由调用方决定；最小化 / 最大化未覆盖时用窗口默认。
fn press_action<V: 'static>(
    actions: &TitleBarActions<V>,
    kind: WindowControlKind,
) -> Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)> {
    match kind {
        WindowControlKind::Close => actions.on_close.clone(),
        WindowControlKind::Minimize => match &actions.on_minimize {
            Some(custom) => {
                let custom = custom.clone();
                Rc::new(move |this, window, _| custom(this, window))
            }
            None => Rc::new(|_, window, _| window.minimize_window()),
        },
        WindowControlKind::Maximize => match &actions.on_maximize {
            Some(custom) => {
                let custom = custom.clone();
                Rc::new(move |this, window, _| custom(this, window))
            }
            None => Rc::new(|_, window, _| window.zoom_window()),
        },
    }
}

/// 单个窗口控制按钮：自定义 SVG 主题集 24px（自带 hover 图案）；gpui 内置
/// 图标 16px 并叠加背景 hover。命中区统一 28×28、圆角 6。
fn control_button<V: 'static>(
    kind: WindowControlKind,
    fallback: IconName,
    icon_set: Option<&'static WindowControlIconSet>,
    hovered: bool,
    ui: &UiTheme,
    hovered_state: &Entity<Option<WindowControlKind>>,
    on_press: Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>,
    cx: &mut Context<V>,
) -> AnyElement {
    let icon = match icon_set {
        Some(set) => img(set.image(kind, hovered))
            .w(px(24.0))
            .h(px(24.0))
            .into_any_element(),
        None => Icon::new(fallback)
            .with_size(component::Size::Size(px(16.0)))
            .into_any_element(),
    };
    let base = div()
        .id(format!("flick-titlebar-button-{}", kind_id(kind)))
        .w(px(28.0))
        .h(px(28.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer();
    // 自定义 SVG 自带 hover 图案，只有 gpui 内置图标才叠加背景 hover。
    let hover_bg = ui.hover_bg;
    let base = if icon_set.is_some() {
        base
    } else {
        base.hover(move |style| style.bg(col(hover_bg)))
    };

    let state = hovered_state.clone();
    base.child(icon)
        .on_hover(cx.listener(move |_this: &mut V, entered: &bool, _, cx| {
            let next = (*entered).then_some(kind);
            state.update(cx, |state: &mut Option<WindowControlKind>, cx| {
                if *state != next {
                    *state = next;
                    cx.notify();
                }
            });
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this: &mut V, _, window, cx| {
                cx.stop_propagation();
                on_press(this, window, cx);
            }),
        )
        .into_any_element()
}

/// 渲染内联 SVG 字节；`Image::from_bytes` 走 gpui 的 SVG 渲染器并保留颜色。
fn render_svg(bytes: &[u8], size: f32) -> AnyElement {
    let source = Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
    img(source)
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

fn kind_id(kind: WindowControlKind) -> &'static str {
    match kind {
        WindowControlKind::Minimize => "minimize",
        WindowControlKind::Maximize => "maximize",
        WindowControlKind::Close => "close",
    }
}
