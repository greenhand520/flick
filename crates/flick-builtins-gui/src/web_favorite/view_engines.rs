//! 搜索引擎分页：列表（编辑/常驻/删除）+ 新增表单。

use flick_builtins::web_favorite::config;
use flick_builtins::web_favorite::model::{AppData, Engine, Icon, RESIDENT_LIMIT};
use gpui_kit::component::Sizable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::web_favorite::common::{
    ICON_SIZE, LABEL_SIZE, card, icon_view, new_id, parse_keywords, rgba_to_hsla, txt,
};
use crate::web_favorite::view::ManagerView;

/// 暂存图标的键（新增搜索引擎表单专用）。
const STAGING_ID: &str = "draft-engine";

/// 模板行里输入框最小宽度；窗口再窄也保持同一行。
const TEMPLATE_INPUT_MIN_W: f32 = 160.0;

/// 「模板」标签与输入框的同一行容器。
///
/// 两个坑让标签掉出了这一行：
/// 1. 行容器带 `flex_wrap`，输入框又没有可缩的宽度 → 宽度不够时整块折行；
/// 2. 标签是裸 `Label`（中文行盒约 18px），而输入框 26px 高，`items_center`
///    只对齐盒子中线，文字会贴着行顶显得「在另一行」。
///
/// 这里标签盒子撑到输入框同样的 26px 高并居中，输入框 `flex_1` 吃掉剩余宽度，
/// 整行 `flex_nowrap` 不再折行。
fn template_row(view: &ManagerView, template_input: &Entity<InputState>) -> Div {
    let palette = view.palette;
    div()
        .flex()
        .flex_nowrap()
        .items_center()
        .gap(px(8.0))
        .w_full()
        // 标签固定不压缩；只有输入框参与伸缩。
        .child(
            div()
                .flex()
                .items_center()
                .flex_none()
                .h(px(26.0))
                .child(txt("模板", LABEL_SIZE, palette.muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(TEMPLATE_INPUT_MIN_W))
                .child(view.engine_input_box(template_input, None)),
        )
}

/// 渲染搜索引擎分页。
pub(in crate::web_favorite) fn render_engines(
    view: &mut ManagerView,
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let icons_dir = view.icons_dir();
    let resident_count = view.read(|data| data.resident_count());
    let engines: Vec<Engine> = view.read(|data| data.engines.clone());
    let mut list = div().flex().flex_col().gap(px(10.0));

    for engine in engines {
        let id = engine.id.clone();
        let icon = config::engine_icon(&engine, icons_dir.as_deref());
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
                    let Some(engine) = data.engines.iter_mut().find(|e| e.id == apply_id) else {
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
            view.delete_button("engine", &id, cx, move |data| {
                data.engines.retain(|e| e.id != apply_id);
                Ok(())
            })
        };

        let icon_controls =
            view.icon_controls(format!("engine-{id}"), &engine.icon, apply_icon, cx);

        list = list.child(
            card(&palette)
                .child(
                    // 第一行：图标 + 常驻开关 + 名称 + 关键词 + 选择图标 +
                    // 删除（紧凑布局；选择图标放关键词输入框后面）。
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon_view(&icon, ICON_SIZE))
                        .child(resident_switch)
                        .child(txt("名称", LABEL_SIZE, palette.muted))
                        .child(view.engine_input_box(&title_input, Some(140.0)))
                        .child(txt("关键词", LABEL_SIZE, palette.muted))
                        .child(view.engine_input_box(&keywords_input, Some(140.0)))
                        .child(icon_controls)
                        .child(delete_button),
                )
                // 第二行：模板文字和输入框同一行（高度与输入框对齐）。
                .child(template_row(view, &template_input)),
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
            // 顶部：左侧常驻计数，右侧「新增/取消」按钮（强调色边框+背景）。
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(counter)
                .child(add_toggle_button(
                    "web-favorite-add-toggle-engine",
                    palette,
                    view.adding,
                    cx,
                )),
        )
        .when(view.adding, |column| {
            column.child(add_engine_row(view, window, cx))
        })
        .child(list)
        .into_any_element()
}

/// 右上角「新增/取消」切换按钮：强调色边框+背景，展开后文字变「取消」。
///
/// 调色板从渲染期间的视图状态读出（主题切换会触发重渲染，颜色随之更新）。
pub(in crate::web_favorite) fn add_toggle_button(
    id: &str,
    palette: crate::web_favorite::common::Palette,
    adding: bool,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let accent = rgba_to_hsla(palette.accent);
    Button::new(SharedString::from(id))
        .small()
        .rounded(px(8.0))
        .line_height(px(20.0))
        .h(px(26.0))
        .border_1()
        .border_color(accent)
        .bg(accent)
        .label(if adding { "取消" } else { "新增" })
        .on_click(cx.listener(move |this, _event, _window, cx| {
            // 展开时只是切状态；收起（取消）时丢弃暂存图标。
            if this.adding {
                this.collapse_adding();
            } else {
                this.adding = true;
            }
            cx.notify();
        }))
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
    // 暂存图标的预览：还没转正，直接从暂存路径渲染。
    let staged_icon = view
        .staged_icons
        .get(STAGING_ID)
        .map(|path| flick_domain::IconRef::Path(path.display().to_string()));
    let pick_icon_button = Button::new("web-favorite-stage-engine-icon")
        .small()
        .outline()
        .rounded(px(8.0))
        .line_height(px(20.0))
        .h(px(26.0))
        .label("选择图标")
        .on_click(cx.listener(move |this, _event, _window, cx| {
            this.stage_picked_icon(STAGING_ID, cx);
        }));
    card(&palette)
        .child(txt("新增搜索引擎", 12.0, palette.text))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    staged_icon
                        .as_ref()
                        .map(|icon| icon_view(icon, ICON_SIZE))
                        .unwrap_or_else(|| {
                            div().w(px(ICON_SIZE)).h(px(ICON_SIZE)).into_any_element()
                        }),
                )
                .child(pick_icon_button)
                .child(view.engine_input_box(&name_input, Some(140.0)))
                .child(view.engine_input_box(&keyword_input, Some(140.0))),
        )
        .child(template_row(view, &template_input))
        .child(
            Button::new("web-favorite-add-engine")
                .small()
                .outline()
                .rounded(px(8.0))
                .line_height(px(20.0))
                .h(px(26.0))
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
                    // 暂存图标先转正；失败则中止添加（表单保留可重试）。
                    let icon = match this.commit_staged_icon(STAGING_ID, &id) {
                        Ok(Some(file)) => Icon::Custom { file },
                        Ok(None) => Icon::Template,
                        Err(reason) => {
                            this.notice = Some(reason);
                            cx.notify();
                            return;
                        }
                    };
                    this.commit(cx, move |data| {
                        data.engines.push(Engine {
                            id,
                            title,
                            keywords,
                            template,
                            icon,
                            resident: false,
                            builtin: false,
                        });
                        Ok(())
                    });
                    this.discard_staged_icon(STAGING_ID);
                    this.clear_drafts(
                        &["engine-title", "engine-keyword", "engine-template"],
                        window,
                        cx,
                    );
                })),
        )
        .into_any_element()
}
