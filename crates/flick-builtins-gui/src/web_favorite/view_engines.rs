//! 搜索引擎分页：列表（编辑/常驻/删除）+ 新增表单。

use flick_builtins::web_favorite::model::{AppData, Engine, Icon, RESIDENT_LIMIT};
use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::web_favorite::common::{new_id, parse_keywords, rgba_to_hsla, txt, card};
use crate::web_favorite::view::ManagerView;

/// 渲染搜索引擎分页。
pub(in crate::web_favorite) fn render_engines(
    view: &mut ManagerView,
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let resident_count = view.read(|data| data.resident_count());
    let engines: Vec<Engine> = view.read(|data| data.engines.clone());
    let mut list = div().flex().flex_col().gap(px(10.0));

    for engine in engines {
        let id = engine.id.clone();
        let title_input = {
            let apply_id = id.clone();
            view.field(
                format!("engine:{id}:title"),
                &engine.title,
                move |data, text| {
                    let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id) else {
                        return Err("该搜索引擎已不存在".into());
                    };
                    if text.trim().is_empty() {
                        return Err("名称不能为空".into());
                    }
                    engine.title = text.trim().to_string();
                    Ok(())
                },
                window,
                cx,
            )
        };
        let keywords_input = {
            let apply_id = id.clone();
            view.field(
                format!("engine:{id}:keywords"),
                &engine.keywords.join(" "),
                move |data, text| {
                    let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id) else {
                        return Err("该搜索引擎已不存在".into());
                    };
                    let keywords = parse_keywords(&text)?;
                    engine.keywords = keywords;
                    Ok(())
                },
                window,
                cx,
            )
        };
        let template_input = {
            let apply_id = id.clone();
            view.field(
                format!("engine:{id}:template"),
                &engine.template,
                move |data, text| {
                    let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id)
                    else {
                        return Err("该搜索引擎已不存在".into());
                    };
                    if text.trim().is_empty() {
                        return Err("搜索模板不能为空".into());
                    }
                    engine.template = text.trim().to_string();
                    Ok(())
                },
                window,
                cx,
            )
        };

        let resident_switch = {
            let apply_id = id.clone();
            Switch::new(format!("web-favorite-resident-{id}"))
                .checked(engine.resident)
                .color(rgba_to_hsla(palette.accent))
                .on_click(cx.listener(move |this, value: &bool, _window, cx| {
                    let wanted = *value;
                    let apply_id = apply_id.clone();
                    this.commit(cx, move |data| {
                        // 常驻上限（需求 3）：超过 `RESIDENT_LIMIT` 直接拒绝，
                        // 由提示区告知用户先关掉别的引擎。
                        if wanted && data.resident_count() >= RESIDENT_LIMIT {
                            return Err(format!(
                                "常驻引擎最多 {RESIDENT_LIMIT} 个，请先关闭其它常驻引擎"
                            ));
                        }
                        let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id)
                        else {
                            return Err("该搜索引擎已不存在".into());
                        };
                        engine.resident = wanted;
                        Ok(())
                    });
                }))
        };

        let apply_icon = {
            let apply_id = id.clone();
            move |data: &mut AppData, icon: Icon| {
                let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id) else {
                    return Err("该搜索引擎已不存在".into());
                };
                engine.icon = icon;
                Ok(())
            }
        };

        let delete_button = if engine.builtin {
            // 内置项可编辑不可删（需求 1 的确认项）。
            div()
                .child(txt("内置", 11.0, palette.muted))
                .into_any_element()
        } else {
            let apply_id = id.clone();
            Button::new(format!("web-favorite-delete-engine-{id}"))
                .small()
                .outline()
                .rounded(px(8.0))
                .label("删除")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    let apply_id = apply_id.clone();
                    this.forget_inputs("engine", &apply_id);
                    this.commit(cx, move |data| {
                        data.engines.retain(|e| e.id != apply_id);
                        Ok(())
                    });
                }))
                .into_any_element()
        };

        let icon_controls = view.icon_controls(format!("engine-{id}"), &engine.icon, apply_icon, cx);

        list = list.child(
            card(&palette)
                // 一行：图标选择 + 常驻开关 + 名称 + 关键词（需求：紧凑布局）。
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon_controls)
                        .child(resident_switch)
                        .child(txt("名称", 11.0, palette.muted))
                        .child(view.input_box(&title_input, Some(140.0)))
                        .child(txt("关键词", 11.0, palette.muted))
                        .child(view.input_box(&keywords_input, Some(140.0)))
                        .child(delete_button),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(txt("模板", 11.0, palette.muted))
                        .child(view.input_box(&template_input, None)),
                ),
        );
    }

    let counter = txt(
        format!("常驻 {resident_count} / {RESIDENT_LIMIT}"),
        11.0,
        palette.muted,
    );
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .w_full()
        .child(
            // 顶部：左侧常驻计数，右侧「新增」按钮（点击展开表单）。
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(counter)
                .child(
                    // 右上角「新增」按钮：点击展开/收起新增表单。
                    Button::new(SharedString::from("web-favorite-add-toggle-engine"))
                        .small()
                        .outline()
                        .rounded(px(8.0))
                        .label("新增")
                        .on_click(cx.listener(
                            move |this, _event, _window, cx| {
                                this.adding = !this.adding;
                                cx.notify();
                            },
                        )),
                ),
        )
        .when(view.adding, |column| {
            column.child(add_engine_row(view, window, cx))
        })
        .child(list)
        .into_any_element()
}

/// 新增搜索引擎的表单行。
fn add_engine_row(
    view: &mut ManagerView,
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let name_input = view.new_draft("engine-title", window, cx);
    let keyword_input = view.new_draft("engine-keyword", window, cx);
    let template_input = view.new_draft("engine-template", window, cx);
    card(&palette)
        .child(txt("新增搜索引擎", 12.0, palette.text))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(view.input_box(&name_input, Some(140.0)))
                .child(view.input_box(&keyword_input, Some(140.0)))
                .child(view.input_box(&template_input, None)),
        )
        .child(
            Button::new("web-favorite-add-engine")
                .small()
                .outline()
                .rounded(px(8.0))
                .label("添加")
                .on_click(cx.listener(move |this, _event, window, cx| {
                    let title = this.draft_text("engine-title", cx);
                    let keywords = this.draft_text("engine-keyword", cx);
                    let template = this.draft_text("engine-template", cx);
                    if title.trim().is_empty() || template.trim().is_empty() {
                        this.notice = Some("名称与模板都要填".into());
                        cx.notify();
                        return;
                    }
                    // 关键词留空时用名称兜底；填了就按规则校验。
                    let keywords = if keywords.trim().is_empty() {
                        match parse_keywords(title.trim()) {
                            Ok(keywords) => keywords,
                            Err(reason) => {
                                this.notice = Some(reason);
                                cx.notify();
                                return;
                            }
                        }
                    } else {
                        match parse_keywords(&keywords) {
                            Ok(keywords) => keywords,
                            Err(reason) => {
                                this.notice = Some(reason);
                                cx.notify();
                                return;
                            }
                        }
                    };
                    let title = title.trim().to_string();
                    let template = template.trim().to_string();
                    let id = new_id("engine");
                    this.commit(cx, move |data| {
                        data.engines.push(Engine {
                            id,
                            title,
                            keywords,
                            template,
                            icon: Icon::Template,
                            resident: false,
                            builtin: false,
                        });
                        Ok(())
                    });
                    this.clear_drafts(&["engine-title", "engine-keyword", "engine-template"], window, cx);
                })),
        )
        .into_any_element()
}

