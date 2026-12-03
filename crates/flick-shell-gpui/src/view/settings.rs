use super::*;
use crate::home::{
    HOME_ABOUT_ROW_HEIGHT, HOME_SETTING_ROW_HEIGHT, enum_index, overview_counters, secret_hint,
};
use crate::home_window::HomeWindowView;

impl HomeWindowView {
    pub(crate) fn render_home_preferences(
        &mut self,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 先克隆出设置分组：下面要调 `&mut self` 的 `render_setting_row`，
        // 直接借用 `self.state.snapshot` 会和可变借用冲突。
        let entries = match &self.state.snapshot {
            Some(snapshot) => snapshot.settings.clone(),
            None => return div().into_any_element(),
        };
        if entries.is_empty() {
            return Label::new("没有可配置的设置项")
                .text_color(col(ui.text_muted))
                .into_any_element();
        }
        let core_entries: Vec<_> = entries
            .iter()
            .filter(|entry| entry.namespace == flick_domain::SettingNamespace::Core)
            .cloned()
            .collect();
        let plugin_entries: Vec<_> = entries
            .iter()
            .filter(|entry| entry.namespace != flick_domain::SettingNamespace::Core)
            .cloned()
            .collect();
        let mut column = div().flex().flex_col().gap(px(12.0)).w_full();
        // 偏好设置固定拆成两张卡片：Flick 通用设置与插件设置。
        for (title, group_entries) in [("Flick 设置", core_entries), ("插件设置", plugin_entries)]
        {
            if group_entries.is_empty() {
                continue;
            }
            let mut card = home_card(ui)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .w_full()
                .child(
                    Label::new(title)
                        .text_size(px(14.0))
                        .text_color(col(ui.text)),
                );
            for entry in &group_entries {
                let mut group = div().flex().flex_col().gap(px(4.0)).w_full();
                if entry.namespace != flick_domain::SettingNamespace::Core {
                    group = group.child(
                        Label::new(entry.label.clone())
                            .text_size(px(13.0))
                            .text_color(col(ui.text_muted)),
                    );
                }
                for declaration in &entry.declarations {
                    group =
                        group.child(self.render_setting_row(entry, declaration, window, ui, cx));
                }
                card = card.child(group);
            }
            column = column.child(card);
        }
        column.into_any_element()
    }

    pub(crate) fn render_setting_row(
        &mut self,
        entry: &flick_domain::SettingsPageEntry,
        declaration: &flick_domain::SettingDecl,
        window: &mut Window,
        ui: &theme::UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use flick_domain::{SettingKind, SettingValue};

        let key = flick_domain::SettingKey::new(entry.namespace.clone(), declaration.key.clone());
        let current = entry.values.get(&declaration.key).cloned();

        let control: AnyElement = if declaration.secret {
            // secret 永不回显：只显示是否已设置。
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Label::new(secret_hint(
                        entry.configured.iter().any(|key| key == &declaration.key),
                    ))
                    .text_size(px(12.0))
                    .text_color(col(ui.text_muted)),
                )
                .into_any_element()
        } else {
            match &declaration.kind {
                SettingKind::Bool => {
                    let checked = matches!(current, Some(SettingValue::Bool(true)));
                    let key_for_click = key.clone();
                    // `ElementId` 只对 `(&'static str, usize/u64/u32/EntityId)` 有
                    // `From` 实现，`(&'static str, &str)` 没有；设置项的 key 是
                    // 运行时字符串，因此用 `String` 走 `From<String>`。
                    Switch::new(format!("flick-setting-switch-{}", declaration.key))
                        .checked(checked)
                        // `Switch` 的回调签名是 `Fn(&bool, &mut Window, &mut App)`，
                        // 自带 window，直接交给 `cx.listener` 即可。
                        .on_click(cx.listener(move |this, value: &bool, _window, _cx| {
                            // 设置写入是「发消息给宿主」，不是本地 UI 事件，
                            // 因此直接走 `host_tx`，不进 `UiEvent::Host`（后者承载 HostToUi）。
                            let _ = this.host_tx.send(UiToHost::SetSetting {
                                key: key_for_click.clone(),
                                value: SettingValue::Bool(*value),
                            });
                        }))
                        // 开关型配置使用主题强调色。
                        .color(crate::theme::color_to_hsla(ui.accent))
                        .into_any_element()
                }
                SettingKind::Enum { variants } => {
                    let selected =
                        enum_index(variants, current.as_ref().and_then(SettingValue::as_str));
                    let variants = variants.clone();
                    let trigger_label = variants
                        .get(selected)
                        .map(|variant| setting_variant_label(variant))
                        .unwrap_or("—")
                        .to_string();
                    let weak_self = cx.entity().downgrade();
                    let key_for_menu = key.clone();
                    Button::new(format!("flick-setting-dropdown-{}", declaration.key))
                        .small()
                        .outline()
                        .rounded(px(self.metrics.radius_button))
                        .border_1()
                        .border_color(col(ui.input_border))
                        .bg(col(ui.input_bg))
                        .text_color(col(ui.text))
                        .label(trigger_label)
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _window, _cx| {
                            for (index, variant) in variants.iter().enumerate() {
                                let variant = variant.clone();
                                let weak_self = weak_self.clone();
                                let key = key_for_menu.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(setting_variant_label(&variant))
                                        .checked(index == selected)
                                        .on_click(move |_, _, app| {
                                            if let Some(this) = weak_self.upgrade() {
                                                let _ = this.update(app, |this, _| {
                                                    let _ =
                                                        this.host_tx.send(UiToHost::SetSetting {
                                                            key: key.clone(),
                                                            value: SettingValue::Enum(
                                                                variant.clone(),
                                                            ),
                                                        });
                                                });
                                            }
                                        }),
                                );
                            }
                            menu
                        })
                        .into_any_element()
                }
                SettingKind::Integer {
                    min,
                    max,
                    step: Some(step),
                } => {
                    let value = match current {
                        Some(SettingValue::Integer(number)) => number,
                        _ => *min,
                    };
                    let unit = declaration
                        .unit
                        .as_ref()
                        .map(|unit| format!(" {unit}"))
                        .unwrap_or_default();
                    let dec = stepped_value(value, *step, *min, *max, -1);
                    let inc = stepped_value(value, *step, *min, *max, 1);
                    let key_dec = key.clone();
                    let key_inc = key.clone();
                    let mut dec_button = div()
                        .id(format!("flick-setting-dec-{}", declaration.key))
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .child(Label::new("−").text_size(px(12.0)).text_color(col(ui.text)));
                    dec_button = match dec {
                        Some(next) => dec_button
                            .cursor_pointer()
                            .hover(|style| style.bg(col(ui.hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    let _ = this.host_tx.send(UiToHost::SetSetting {
                                        key: key_dec.clone(),
                                        value: SettingValue::Integer(next),
                                    });
                                    cx.stop_propagation();
                                }),
                            ),
                        None => dec_button.opacity(0.4),
                    };
                    let mut inc_button = div()
                        .id(format!("flick-setting-inc-{}", declaration.key))
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .child(Label::new("+").text_size(px(12.0)).text_color(col(ui.text)));
                    inc_button = match inc {
                        Some(next) => inc_button
                            .cursor_pointer()
                            .hover(|style| style.bg(col(ui.hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    let _ = this.host_tx.send(UiToHost::SetSetting {
                                        key: key_inc.clone(),
                                        value: SettingValue::Integer(next),
                                    });
                                    cx.stop_propagation();
                                }),
                            ),
                        None => inc_button.opacity(0.4),
                    };
                    div()
                        .h(px(28.0))
                        .px(px(8.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .rounded(px(self.metrics.radius_button))
                        .border_1()
                        .border_color(col(ui.input_border))
                        .bg(col(ui.input_bg))
                        .child(dec_button)
                        .child(
                            Label::new(format!("{value}{unit}"))
                                .text_size(px(12.0))
                                .text_color(col(ui.text)),
                        )
                        .child(inc_button)
                        .into_any_element()
                }
                SettingKind::Integer { .. } | SettingKind::String | SettingKind::Path => {
                    // `step: None` 的整数走这里，与既有实现一致：200px 单行输入框。
                    let initial = current
                        .as_ref()
                        .and_then(|value| match value {
                            SettingValue::Integer(number) => Some(number.to_string()),
                            other => other.as_str().map(str::to_string),
                        })
                        .unwrap_or_default();
                    let input = self.setting_input(&key, &declaration.kind, &initial, window, cx);
                    div()
                        .w(px(200.0))
                        .flex_none()
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .rounded(px(self.metrics.radius_button))
                                .border_1()
                                .border_color(col(ui.input_border))
                                .bg(col(ui.input_bg))
                                .px(px(8.0))
                                .with_size(gpui_kit::component::Size::Small),
                        )
                        .into_any_element()
                }
                SettingKind::Accelerator => {
                    let display = match current {
                        Some(SettingValue::Accelerator(value)) if !value.is_empty() => value,
                        _ => "未配置".to_string(),
                    };
                    let capturing = self
                        .capturing_accelerator
                        .as_ref()
                        .is_some_and(|active| active.key == declaration.key);
                    let text = if capturing {
                        "按下组合键…".to_string()
                    } else {
                        display
                    };
                    let key_for_capture = key.clone();
                    div()
                        .id(format!("flick-setting-accelerator-{}", declaration.key))
                        .w(px(160.0))
                        .h(px(24.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(BUTTON_RADIUS))
                        .border_1()
                        .border_color(col(ui.input_border))
                        .cursor_pointer()
                        .bg(col(ui.input_bg))
                        .text_color(col(if capturing { ui.selected_fg } else { ui.text }))
                        .hover(|style| style.bg(col(ui.hover_bg)))
                        .child(Label::new(text).text_size(px(12.0)).truncate())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.capturing_accelerator = Some(key_for_capture.clone());
                                // 先让宿主释放全局键，否则按已注册的组合键会被 Portal 抢走。
                                let _ = this
                                    .host_tx
                                    .send(UiToHost::SuspendShortcuts { suspended: true });
                                // 捕获期间把焦点留在主页窗口上，确保按键仍走 capture 链。
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .into_any_element()
                }
                SettingKind::Json => {
                    let initial = current
                        .as_ref()
                        .and_then(|value| match value {
                            SettingValue::Json(json) => serde_json::to_string(json).ok(),
                            other => other.as_str().map(str::to_string),
                        })
                        .unwrap_or_default();
                    let input = self.setting_input(&key, &declaration.kind, &initial, window, cx);
                    div()
                        .w(px(200.0))
                        .flex_none()
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .rounded(px(self.metrics.radius_button))
                                .border_1()
                                .border_color(col(ui.input_border))
                                .bg(col(ui.input_bg))
                                .px(px(8.0))
                                .with_size(gpui_kit::component::Size::Small),
                        )
                        .into_any_element()
                }
            }
        };

        div()
            .h(px(HOME_SETTING_ROW_HEIGHT))
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                // `min_w(0)` + `truncate`：说明文字再长也只截断显示，
                // 不会把右侧控件推出面板。
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(
                        Label::new(declaration.label.clone())
                            .truncate()
                            .text_color(col(ui.text)),
                    )
                    .child(
                        Label::new(declaration.description.clone())
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(col(ui.text_muted)),
                    ),
            )
            // 所有控件放固定宽度容器并右对齐，保证设置值列在视觉上对齐。
            .child(
                div()
                    .w(px(200.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(control),
            )
            .into_any_element()
    }

    pub(crate) fn setting_input(
        &mut self,
        key: &flick_domain::SettingKey,
        kind: &flick_domain::SettingKind,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let cache_key = key.qualified();
        if let Some(input) = self.home_inputs.get(&cache_key).cloned() {
            // 快照刷新（重置、外部改动）后同步回控件；正在编辑时不打断用户输入。
            let w = &mut *window;
            input.update(cx, |state, cx| {
                if !state.focus_handle(cx).is_focused(w) && state.value().to_string() != initial {
                    state.set_value(initial.to_string(), w, cx);
                }
            });
            return input;
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial.to_string(), window, cx);
            state
        });
        let key_for_change = key.clone();
        let kind = kind.clone();
        let sub = cx.subscribe_in(&input, window, move |this, state, event, _window, cx| {
            if let InputEvent::Change = event {
                let text = state.read(cx).value().to_string();
                // 类型不符或越界时只丢弃本次改动，界面上保留用户输入。
                if let Some(value) = setting_value_from_text(&kind, &text) {
                    let _ = this.host_tx.send(UiToHost::SetSetting {
                        key: key_for_change.clone(),
                        value,
                    });
                }
            }
        });
        self._subscriptions.push(sub);
        self.home_inputs.insert(cache_key, input.clone());
        input
    }

    pub(crate) fn render_home_about(&self, ui: &theme::UiTheme) -> AnyElement {
        let Some(snapshot) = &self.state.snapshot else {
            return div().into_any_element();
        };
        let (plugins, actions, _) = overview_counters(snapshot);
        let rows = [
            ("应用", flick_domain::APP_ID.to_string()),
            ("版本", env!("CARGO_PKG_VERSION").to_string()),
            (
                "构建",
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
                .to_string(),
            ),
            ("插件数", plugins.to_string()),
            ("动作数", actions.to_string()),
        ];
        let mut column = div().flex().flex_col().gap(px(2.0)).w_full();
        for (label, value) in rows {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(label)
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(value)
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        for (name, path) in &snapshot.paths {
            column = column.child(
                div()
                    .h(px(HOME_ABOUT_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().w(px(72.0)).flex_none().child(
                            Label::new(name.clone())
                                .text_size(px(12.0))
                                .text_color(col(ui.text_muted)),
                        ),
                    )
                    .child(
                        Label::new(path.clone())
                            .text_size(px(12.0))
                            .text_color(col(ui.text)),
                    ),
            );
        }
        column.into_any_element()
    }
}
