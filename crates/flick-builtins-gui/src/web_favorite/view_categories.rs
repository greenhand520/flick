//! 分类管理分页：列表（重命名/图标/删除）+ 新增表单。

use flick_builtins::web_favorite::config;
use flick_builtins::web_favorite::model::{AppData, Category, Icon, DEFAULT_CATEGORY_ID};
use gpui_kit::component::button::Button;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::web_favorite::common::{ICON_SIZE, icon_view, new_id, txt, card};
use crate::web_favorite::view::ManagerView;


/// 渲染分类分页。
pub(in crate::web_favorite) fn render_categories(
    view: &mut ManagerView,
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let icons_dir = view.icons_dir();
    let (categories, sites) = view.read(|data| (data.categories.clone(), data.sites.clone()));
    let mut list = div().flex().flex_col().gap(px(10.0));

    for category in categories {
        let id = category.id.clone();
        let icon = config::category_icon(&category, icons_dir.as_deref());
        let count = sites
            .iter()
            .filter(|site| site.category_id.as_deref() == Some(id.as_str()))
            .count();
        let title_input = {
            let apply_id = id.clone();
            view.field(
                format!("category:{id}:title"),
                &category.title,
                move |data, text| {
                    let Some(category) =
                        data.categories.iter_mut().find(|c| c.id == apply_id)
                    else {
                        return Err("该分类已不存在".into());
                    };
                    if text.trim().is_empty() {
                        return Err("名称不能为空".into());
                    }
                    category.title = text.trim().to_string();
                    Ok(())
                },
                window,
                cx,
            )
        };
        let apply_icon = {
            let apply_id = id.clone();
            move |data: &mut AppData, icon: Icon| {
                let Some(category) = data.categories.iter_mut().find(|c| c.id == apply_id)
                else {
                    return Err("该分类已不存在".into());
                };
                category.icon = icon;
                Ok(())
            }
        };
        let icon_controls = view.icon_controls(format!("category-{id}"), &category.icon, apply_icon, cx);

        let delete_button = if category.builtin || id == DEFAULT_CATEGORY_ID {
            div()
                .child(txt("默认分类不可删除", 11.0, palette.muted))
                .into_any_element()
        } else {
            let apply_id = id.clone();
            Button::new(format!("web-favorite-delete-category-{id}"))
                .small()
                .outline()
                .rounded(px(8.0))
                .label("删除")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    let apply_id = apply_id.clone();
                    this.forget_inputs("category", &apply_id);
                    this.commit(cx, move |data| {
                        // 删分类时把其下网站挪回默认分类，避免出现孤儿。
                        let fallback = data.default_category_id().to_string();
                        for site in &mut data.sites {
                            if site.category_id.as_deref() == Some(apply_id.as_str()) {
                                site.category_id = Some(fallback.clone());
                            }
                        }
                        data.categories.retain(|c| c.id != apply_id);
                        Ok(())
                    });
                }))
                .into_any_element()
        };

        list = list.child(
            card(&palette)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon_view(&icon, ICON_SIZE))
                        .child(view.engine_input_box(&title_input, Some(160.0)))
                        .child(txt(format!("{count} 个网站"), 11.0, palette.muted)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(icon_controls)
                        .child(delete_button),
                ),
        );
    }

    // 顶部：右侧「新增/取消」按钮（强调色边框+背景）。
    let header = div().flex().items_center().justify_between().child(
        crate::web_favorite::view_engines::add_toggle_button(
            "web-favorite-add-toggle-category",
            palette,
            view.adding,
            cx,
        ),
    );

    let draft = view.new_draft("category-title", window, cx);
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .w_full()
        .child(header)
        .when(view.adding, |column| {
            let staging_id = "draft-category";
            // 暂存图标预览 + 选择按钮（先存运行目录，添加时转正）。
            let staged_icon = view
                .staged_icons
                .get(staging_id)
                .map(|path| flick_domain::IconRef::Path(path.display().to_string()));
            let pick_button = Button::new("web-favorite-stage-category-icon")
                .small()
                .outline()
                .rounded(px(8.0))
                .label("选择图标")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.stage_picked_icon("draft-category", cx);
                }));
            column.child(
                card(&palette)
                    .child(txt("新增分类", 12.0, palette.text))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(staged_icon
                                .as_ref()
                                .map(|icon| icon_view(icon, ICON_SIZE))
                                .unwrap_or_else(|| {
                                    div().w(px(ICON_SIZE)).h(px(ICON_SIZE)).into_any_element()
                                }))
                            .child(pick_button)
                            .child(view.engine_input_box(&draft, Some(160.0)))
                            .child(
                                Button::new("web-favorite-add-category")
                                    .small()
                                    .outline()
                                    .rounded(px(8.0))
                                    .label("添加")
                                    .on_click(cx.listener(
                                        move |this, _event, window, cx| {
                                            let title =
                                                this.draft_text("category-title", cx);
                                            if title.trim().is_empty() {
                                                this.notice = Some("分类名称不能为空".into());
                                                cx.notify();
                                                return;
                                            }
                                            let title = title.trim().to_string();
                                            let id = new_id("category");
                                            let icon = match this.commit_staged_icon("draft-category", &id) {
                                                Ok(Some(file)) => Icon::Custom { file },
                                                Ok(None) => Icon::Template,
                                                Err(reason) => {
                                                    this.notice = Some(reason);
                                                    cx.notify();
                                                    return;
                                                }
                                            };
                                            this.commit(cx, move |data| {
                                                data.categories.push(Category {
                                                    id,
                                                    title,
                                                    icon,
                                                    builtin: false,
                                                });
                                                Ok(())
                                            });
                                            this.discard_staged_icon("draft-category");
                                            this.clear_drafts(
                                                &["category-title"],
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                            ),
                    ),
            )
        })
        .child(list)
        .into_any_element()
}

