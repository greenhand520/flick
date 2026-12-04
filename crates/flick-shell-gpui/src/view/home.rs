use super::*;
use gpui_kit::component::button::ButtonVariants;
use crate::home::{
    HOME_ACTION_ROW_HEIGHT, HOME_BAR_ROW_HEIGHT, HOME_CHART_HEIGHT, HOME_NAV_ROW_HEIGHT,
    HOME_NAV_WIDTH, HOME_PADDING, HOME_ROW_HEIGHT, HomePage, bar_segments, format_size,
    overview_counters, relative_time,
};
use crate::home_window::{HomeEvent, HomeWindowView};
use crate::window_controls::{self, WindowControlKind};

impl HomeWindowView {
    pub(crate) fn render_home(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("flick-home")
            .w_full()
            .flex_1()
            // flex 子项默认 min-height:auto 会被内容撑高，导致主页高度超过面板
            // 且内部滚动区拿不到确定高度；归零后由面板固定高度约束滚动链。
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .gap(px(12.0))
            // 四边内边距保持一致：主页与面板顶部之间也留 16px。
            .p(px(HOME_PADDING))
            .child(self.render_home_nav(ui, cx))
            .child(self.render_home_content(window, ui, cx))
            .into_any_element()
    }

    pub(crate) fn render_home_nav(
        &self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut nav = div()
            .id("flick-home-nav")
            .w(px(HOME_NAV_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.0));
        for (index, page) in HomePage::all().into_iter().enumerate() {
            let selected = self.state.page == page;
            let (bg, fg) = if selected {
                (ui.nav_selected, ui.text)
            } else {
                (ui.panel_bg, ui.text)
            };
            let mut row = div()
                .id(("flick-home-nav-row", index))
                .h(px(HOME_NAV_ROW_HEIGHT))
                .w_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .rounded(px(self.metrics.radius_card))
                .cursor_pointer()
                .bg(col(bg))
                .text_color(col(fg))
                .child(Icon::new(page.icon()).with_size(gpui_kit::component::Size::Small))
                .child(Label::new(page.title()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.dispatch_home(HomeEvent::SelectPage(page), window, cx);
                        cx.stop_propagation();
                    }),
                );
            if !selected {
                row = row.hover(|style| style.bg(col(ui.hover_bg)));
            }
            nav = nav.child(row);
        }
        nav.into_any_element()
    }

    pub(crate) fn render_home_content(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pb(px(8.0))
            .child(
                Label::new(self.state.page.title())
                    .text_size(px(16.0))
                    .text_color(col(ui.text)),
            );

        let body: AnyElement = if let Some(error) = &self.state.error {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Label::new(error.clone()).text_color(col(ui.text_muted)))
                .into_any_element()
        } else if self.state.snapshot.is_none() {
            div()
                .child(Label::new("正在加载…").text_color(col(ui.text_muted)))
                .into_any_element()
        } else {
            match self.state.page {
                HomePage::Overview => self.render_home_overview(ui, cx),
                HomePage::Plugins => self.render_home_plugins(ui),
                HomePage::Shortcuts => self.render_home_shortcuts(ui),
                HomePage::Actions => self.render_home_actions(ui),
                HomePage::Preferences => self.render_home_preferences(window, ui, cx),
                HomePage::About => self.render_home_about(ui),
            }
        };

        // 概览页已经由多张卡片组成；其余页面统一放进一张内容卡片，
        // 与参考设计的卡片底色、边框和 13px 圆角保持一致。
        let body = if matches!(
            self.state.page,
            HomePage::Overview | HomePage::Preferences
        ) {
            // 概览页与偏好设置自己就是多卡片布局，不再套外层卡片。
            body
        } else {
            home_card(ui).child(body).into_any_element()
        };

        // `min_w(0)` 是关键：flex item 的 min-width 默认是 auto，内容固有宽度
        // （长设置说明、Enum 多 chip 行）会顶住父容器，让内容溢出面板右边界。
        div()
            .id("flick-home-content")
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("flick-home-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    // flex 子项默认 min-height:auto 会被内容撑高，导致插件设置
                    // 超出面板后无法滚动；显式归零后由 overflow_y_scroll 接管。
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }

    pub(crate) fn render_home_overview(
        &self,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let mut column = div().flex().flex_col().gap(px(12.0)).w_full();

        // 统计卡片
        let (plugins, actions, surfaces) = overview_counters(snapshot);
        column = column.child(
            div()
                .w_full()
                .flex()
                .gap(px(self.metrics.row_gap))
                .child(stat_card("插件", plugins, ui))
                .child(stat_card("动作", actions, ui))
                .child(stat_card("页面", surfaces, ui)),
        );

        // 最近使用
        let mut recent = div().flex().flex_col().gap(px(2.0)).w_full();
        recent = recent.child(Label::new("最近使用").text_color(col(ui.text_muted)));
        if snapshot.recent.is_empty() {
            recent = recent.child(Label::new("还没有使用记录").text_color(col(ui.text_muted)));
        } else {
            let now = flick_domain::now_secs();
            for entry in snapshot.recent.iter().take(8) {
                let action_id = entry.action_id.clone();
                recent = recent.child(
                    div()
                        .id(format!("flick-recent-{}", entry.action_id))
                        .h(px(HOME_ROW_HEIGHT))
                        .w_full()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(BUTTON_RADIUS))
                        .cursor_pointer()
                        .hover(|style| style.bg(col(ui.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                // 主页条目直接执行：独立的 `InvokeAction` 通道
                                // （不参与候选身份校验，因为主页条目没有查询代次）。
                                this.dispatch_home(
                                    HomeEvent::InvokeAction {
                                        action_id: action_id.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                        .child(
                            Label::new(entry.plugin_id.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        )
                        .child(
                            Label::new(relative_time(entry.used_at_secs, now))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        column = column.child(home_card(ui).child(recent));

        // 磁盘条形图
        column = column.child(home_card(ui).child(self.render_home_chart(ui)));

        // 备份/恢复入口
        column = column.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    Button::new("flick-home-backup")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("备份")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.notice = Some("备份功能即将支持".to_string());
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("flick-home-restore")
                        .outline()
                        .rounded(px(BUTTON_RADIUS))
                        .label("恢复")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.notice = Some("恢复功能即将支持".to_string());
                            cx.notify();
                        })),
                ),
        );

        if let Some(notice) = &self.state.notice {
            column = column.child(
                Label::new(notice.clone())
                    .text_size(px(12.0))
                    .text_color(col(ui.text_muted)),
            );
        }

        column.into_any_element()
    }

    pub(crate) fn render_home_chart(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let max_total = snapshot
            .plugins
            .iter()
            .map(|plugin| plugin.size.total())
            .max()
            .unwrap_or(0);
        let mut chart = div()
            .id("flick-home-chart")
            .w_full()
            .h(px(HOME_CHART_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0));
        if max_total == 0 {
            chart = chart.child(Label::new("暂无占用数据").text_color(col(ui.text_muted)));
            return chart.into_any_element();
        }
        for plugin in &snapshot.plugins {
            let mut bar = div()
                .flex()
                .h(px(14.0))
                .w_full()
                .rounded(px(4.0))
                .overflow_hidden();
            for (index, ratio) in bar_segments(&plugin.size, max_total) {
                let color = match index {
                    0 => ui.chart_data,
                    1 => ui.chart_cache,
                    2 => ui.chart_tmp,
                    _ => ui.chart_body,
                };
                bar = bar.child(
                    div()
                        .h_full()
                        // `relative(f32)` 来自 gpui 的 geometry 模块（`use gpui_kit::*;` 已带入）。
                        .flex_basis(relative(ratio))
                        .bg(col(color)),
                );
            }
            chart = chart.child(
                div()
                    .h(px(HOME_BAR_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .child(Label::new(plugin.name.clone()).text_size(px(12.0))),
                    )
                    .child(div().flex_1().child(bar))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(format_size(plugin.size.total()))
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    ),
            );
        }
        // 图例
        chart = chart.child(
            div()
                .flex()
                .gap(px(10.0))
                .pt(px(6.0))
                .child(legend(ui.chart_data, "数据", ui))
                .child(legend(ui.chart_cache, "缓存", ui))
                .child(legend(ui.chart_tmp, "临时", ui))
                .child(legend(ui.chart_body, "本体", ui)),
        );
        chart.into_any_element()
    }

    pub(crate) fn render_home_plugins(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        if snapshot.plugins.is_empty() && snapshot.plugin_failures.is_empty() {
            return Label::new("还没有安装任何插件")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        if !snapshot.plugin_failures.is_empty() {
            column = column.child(
                Label::new(format!("注册失败（{}）", snapshot.plugin_failures.len()))
                    .text_size(px(11.0))
                    .text_color(col(ui.text_muted)),
            );
            for failure in &snapshot.plugin_failures {
                column = column.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .w_full()
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(Label::new(failure.name.clone()).text_color(col(ui.text)))
                                .child(
                                    Label::new(failure.plugin_id.clone())
                                        .text_size(px(11.0))
                                        .text_color(col(ui.text_muted)),
                                ),
                        )
                        .child(
                            Label::new(failure.summary.clone())
                                .text_size(px(11.0))
                                .text_color(col(ui.text_muted)),
                        ),
                );
            }
        }
        for plugin in &snapshot.plugins {
            column = column.child(
                div()
                    .h(px(HOME_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(plugin.name.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(format!("v{}", plugin.version))
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(plugin.author.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    )
                    .child(
                        Label::new(format!(
                            "{} 动作 · {} 页面 · {}",
                            plugin.action_count,
                            plugin.surface_count,
                            format_size(plugin.size.total())
                        ))
                        .text_size(px(11.0))
                        .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    pub(crate) fn render_home_shortcuts(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        if snapshot.shortcuts.is_empty() {
            return Label::new("还没有绑定快捷键")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for binding in &snapshot.shortcuts {
            column = column.child(
                div()
                    .h(px(HOME_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(binding.shortcut.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(binding.label.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    pub(crate) fn render_home_actions(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        if snapshot.actions.is_empty() {
            return Label::new("还没有注册任何动作")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for entry in &snapshot.actions {
            column = column.child(
                div()
                    .h(px(HOME_ACTION_ROW_HEIGHT))
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Label::new(entry.title.clone()).text_color(col(ui.text)))
                    .child(
                        Label::new(entry.plugin_id.clone())
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }
        column.into_any_element()
    }

    /// 窗口根渲染：自绘标题栏（「主页」+ 最小化/最大化/关闭）+ 六页内容。
    pub(crate) fn render_home_window_root(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<HomeWindowView>,
    ) -> AnyElement {
        // 标题栏：左侧「主页」，右侧窗口控制按钮；空白处拖动窗口。
        let mut titlebar = div()
            .id("flick-home-titlebar")
            .h(px(crate::detached::DETACHED_TITLEBAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(4.0))
            .pl(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());
        titlebar = titlebar.child(
            div()
                .id("flick-home-title")
                .h(px(crate::detached::DETACHED_TITLEBAR_HEIGHT))
                .flex()
                .items_center()
                .max_w(px(160.0))
                .flex_none()
                .truncate()
                .child(Label::new("主页").text_size(px(16.0))),
        );
        titlebar = titlebar.child(div().flex_1());
        let icon_set = window_controls::icon_set(self.window_controls, self.theme.mode.into());
        let hovered_kind = self.control_hover;
        macro_rules! button {
            ($id:literal, $kind:expr, $fallback:expr) => {{
                let kind: WindowControlKind = $kind;
                let fallback: IconName = $fallback;
                let hovered = hovered_kind == Some(kind);
                // 关闭图标按文字字号 16px 设置；其余按钮沿用 20px。
                let icon_size = if kind == WindowControlKind::Close { 16.0 } else { 20.0 };
                let icon = match icon_set {
                    Some(set) => img(set.image(kind, hovered))
                        .w(px(icon_size))
                        .h(px(icon_size))
                        .into_any_element(),
                    None => Icon::new(fallback)
                        .with_size(gpui_kit::component::Size::Size(px(icon_size)))
                        .into_any_element(),
                };
                let base = div()
                    .id($id)
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer();
                // 自定义 SVG 自带 hover 图案，只有 gpui 内置图标才叠加背景 hover。
                let base = if icon_set.is_some() {
                    base
                } else {
                    base.hover(|style| style.bg(col(ui.hover_bg)))
                };
                base.child(icon).on_hover(cx.listener(move |this, hovered, _, cx| {
                    this.set_control_hover(kind, *hovered, cx);
                }))
            }};
        }
        titlebar = titlebar
            .child(
                button!(
                    "flick-home-minimize",
                    WindowControlKind::Minimize,
                    IconName::WindowMinimize
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, window, cx| {
                        cx.stop_propagation();
                        window.minimize_window();
                    }),
                ),
            )
            .child(
                button!(
                    "flick-home-zoom",
                    WindowControlKind::Maximize,
                    IconName::WindowMaximize
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, window, cx| {
                        cx.stop_propagation();
                        window.zoom_window();
                    }),
                ),
            );
        titlebar = titlebar.child(
            button!(
                "flick-home-close",
                WindowControlKind::Close,
                IconName::WindowClose
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| {
                    cx.stop_propagation();
                    let _ = this.home_close_tx.send(());
                }),
            ),
        );

        let root = div()
            .id("flick-home-window-root")
            .w_full()
            .h_full()
            .bg(col(ui.panel_bg))
            .text_color(col(ui.text))
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .key_context("FlickHomeWindow")
            .on_action(cx.listener(Self::on_close_home))
            .child(titlebar);

        // 内容区：标题栏下方，保留原有内边距与间距。
        let mut content = div()
            .id("flick-home-content-wrap")
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .p(px(HOME_PADDING))
            .pt(px(0.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        // 快照失败横幅：错误未清除前始终可见。
        if let Some(error) = &self.state.error {
            content = content.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(self.metrics.radius_card))
                    .bg(col(ui.surface))
                    .child(
                        Label::new(error.clone())
                            .text_size(px(12.0))
                            .text_color(col(ui.text_muted)),
                    ),
            );
        }

        // 一次性通知 + 关闭按钮。
        if let Some(notice) = &self.state.notice {
            let text = notice.clone();
            content = content.child(
                div()
                    .id("flick-home-notice")
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(self.metrics.radius_card))
                    .bg(col(ui.surface))
                    .child(
                        Label::new(text)
                            .text_size(px(12.0))
                            .text_color(col(ui.text_muted))
                            .flex_grow(1.0),
                    )
                    .child(
                        Button::new("flick-home-notice-dismiss")
                            .outline()
                            .rounded(px(BUTTON_RADIUS))
                            .label("关闭")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch_home(HomeEvent::DismissNotice, window, cx);
                            })),
                    ),
            );
        }

        // 补参输入行：动作声明需要额外输入时，在六页内容上方收集。
        if self.state.pending_input.is_some() {
            content = content.child(self.render_needs_input(window, ui, cx));
        }

        content = content.child(self.render_home(window, ui, cx));
        root.child(content).into_any_element()
    }

    /// 补参输入卡：标题 + 输入框（预填）+「提交」。
    pub(crate) fn render_needs_input(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<HomeWindowView>,
    ) -> AnyElement {
        let Some(prompt) = self.state.pending_input.clone() else {
            return div().into_any_element();
        };
        let needs_input = self.needs_input.clone();
        // 占位文字跟随动作声明；只在变化时写入控件。
        needs_input.update(cx, |state, cx| {
            state.set_placeholder(prompt.placeholder.clone(), window, cx);
        });
        div()
            .id("flick-home-needs-input")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(self.metrics.radius_card))
            .bg(col(ui.surface))
            .border_1()
            .border_color(col(ui.border))
            .p(px(10.0))
            .child(
                Label::new(prompt.label)
                    .text_size(px(13.0))
                    .text_color(col(ui.text)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .child(
                        Input::new(&needs_input)
                            .w_full()
                            .with_size(gpui_kit::component::Size::Large),
                    )
                    .child(
                        Button::new("flick-home-needs-input-submit")
                            .primary()
                            .rounded(px(BUTTON_RADIUS))
                            .label("提交")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let text = this.needs_input.read(cx).value().to_string();
                                this.dispatch_home(HomeEvent::SubmitNeedsInput { text }, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
