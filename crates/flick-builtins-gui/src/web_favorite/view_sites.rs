//! 网站分页：按分类分组列表 + 单行编辑 + 新增表单。

use flick_builtins::web_favorite::config;
use flick_builtins::web_favorite::model::{AppData, Category, Icon, Site};
use flick_ui::col;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::web_favorite::common::{ICON_SIZE, MenuEntry, MenuHandler, icon_view, new_id, txt, card};
use crate::web_favorite::view::{COLLAPSE_THRESHOLD, ManagerView};


/// 渲染网站分页（按分类分组）。
pub(in crate::web_favorite) fn render_sites(
    view: &mut ManagerView,
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let icons_dir = view.icons_dir();
    let (sites, categories, default_id) = view.read(|data| {
        (
            data.sites.clone(),
            data.categories.clone(),
            data.default_category_id().to_string(),
        )
    });
    let mut list = div().flex().flex_col().gap(px(12.0));

    // 顶部：右侧「新增/取消」按钮（强调色边框+背景，复用引擎分页的组件）。
    let header = div().flex().items_center().justify_between().child(
        crate::web_favorite::view_engines::add_toggle_button(
            "web-favorite-add-toggle-site",
            palette,
            view.adding,
            cx,
        ),
    );

    for category in &categories {
        let in_category: Vec<Site> = sites
            .iter()
            .filter(|site| {
                site.category_id
                    .as_deref()
                    .unwrap_or(&default_id)
                    == category.id
            })
            .cloned()
            .collect();
        // 收起状态：站点数达到 `COLLAPSE_THRESHOLD` 默认收起；点击卡片
        // 头部切换并记为手动覆盖（此后该分类按用户的选择走）。
        let big = in_category.len() >= COLLAPSE_THRESHOLD;
        let collapsed = view
            .collapsed_categories
            .get(&category.id)
            .copied()
            .unwrap_or(big);

        let header_row = {
            let category_id = category.id.clone();
            let count = in_category.len();
            div()
                .id(format!("web-favorite-category-toggle-{category_id}"))
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|style| style.opacity(0.88))
                .child(icon_view(
                    &config::category_icon(category, icons_dir.as_deref()),
                    ICON_SIZE,
                ))
                .child(txt(
                    format!("{}（{}）", category.title, count),
                    12.0,
                    palette.text,
                ))
                .when(count > 0, |row| {
                    // 右上角展开/收起指示（整行头部可点）。
                    row.child(
                        div()
                            .flex()
                            .flex_1()
                            .justify_end()
                            .child(txt(
                                if collapsed { "展开 ▸" } else { "收起 ▾" },
                                11.0,
                                palette.muted,
                            )),
                    )
                })
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this, _event, _window, cx| {
                        // 以当前展示状态为基准翻转；缺省时用阈值默认值补齐。
                        let category_id = category_id.clone();
                        let current = this
                            .collapsed_categories
                            .entry(category_id)
                            .or_insert(big);
                        *current = !*current;
                        cx.notify();
                    }),
                )
        };
        let mut group = card(&palette).child(header_row);
        if in_category.is_empty() {
            group = group.child(txt("该分类下还没有网站", 11.0, palette.muted));
        } else if collapsed {
            group = group.child(txt(
                format!("已收起 {} 个网站，点击头部展开", in_category.len()),
                11.0,
                palette.muted,
            ));
        } else {
            for site in in_category {
                group = group.child(site_row(view, &site, &categories, window, cx));
            }
        }
        list = list.child(group);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .w_full()
        .child(header)
        .when(view.adding, |column| {
            column.child(add_site_row(view, &categories, window, cx))
        })
        .child(list)
        .into_any_element()
}

/// 单行网站编辑。
fn site_row(
    view: &mut ManagerView,
    site: &Site,
    categories: &[Category],
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let id = site.id.clone();
    let icon = config::site_icon(site, view.icons_dir().as_deref());

    let title_input = {
        let apply_id = id.clone();
        view.field(
            format!("site:{id}:title"),
            &site.title,
            move |data, text| {
                let Some(site) = data.sites.iter_mut().find(|s| s.id == apply_id) else {
                    return Err("该网站已不存在".into());
                };
                if text.trim().is_empty() {
                    return Err("名称不能为空".into());
                }
                site.title = text.trim().to_string();
                Ok(())
            },
            window,
            cx,
        )
    };
    let home_input = {
        let apply_id = id.clone();
        view.field(
            format!("site:{id}:home"),
            &site.home,
            move |data, text| {
                let Some(site) = data.sites.iter_mut().find(|s| s.id == apply_id) else {
                    return Err("该网站已不存在".into());
                };
                if text.trim().is_empty() {
                    return Err("首页地址不能为空".into());
                }
                site.home = text.trim().to_string();
                Ok(())
            },
            window,
            cx,
        )
    };
    let search_input = {
        let apply_id = id.clone();
        view.field(
            format!("site:{id}:search"),
            site.search.as_deref().unwrap_or_default(),
            move |data, text| {
                let Some(site) = data.sites.iter_mut().find(|s| s.id == apply_id) else {
                    return Err("该网站已不存在".into());
                };
                let trimmed = text.trim();
                site.search = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
                Ok(())
            },
            window,
            cx,
        )
    };

    let apply_icon = {
        let apply_id = id.clone();
        move |data: &mut AppData, icon: Icon| {
            let Some(site) = data.sites.iter_mut().find(|s| s.id == apply_id) else {
                return Err("该网站已不存在".into());
            };
            site.icon = icon;
            Ok(())
        }
    };
    let icon_controls = view.icon_controls(format!("site-{id}"), &site.icon, apply_icon, cx);

    let category_controls = category_picker(view, site, categories, cx);

    let delete_button = if site.builtin {
        div()
            .child(txt("内置", 11.0, palette.muted))
            .into_any_element()
    } else {
        let apply_id = id.clone();
        Button::new(format!("web-favorite-delete-site-{id}"))
            .small()
            .outline()
            .rounded(px(8.0))
            .label("删除")
            .on_click(cx.listener(move |this, _event, _window, cx| {
                let apply_id = apply_id.clone();
                this.forget_inputs("site", &apply_id);
                this.commit(cx, move |data| {
                    data.sites.retain(|s| s.id != apply_id);
                    Ok(())
                });
            }))
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(col(palette.bg))
        .border_1()
        .border_color(col(palette.border))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon_view(&icon, ICON_SIZE))
                .child(view.site_input_box(&title_input, Some(140.0)))
                .child(txt("首页", 11.0, palette.muted))
                .child(view.site_input_box(&home_input, Some(220.0)))
                .child(delete_button),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(txt("站内搜索", 11.0, palette.muted))
                .child(view.site_input_box(&search_input, None)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(category_controls)
                .child(icon_controls),
        )
        .into_any_element()
}

/// 网站的分类选择：点按钮弹出分类菜单。
///
/// 菜单项的回调必须 `'static`，而 `cx` 是借用来的，所以每个选项的
/// listener 在进菜单构建闭包**之前**就用 `cx.listener` 造好（它只捕获
/// `WeakEntity` 与自有数据），构建闭包只搬运这些已造好的回调。
fn category_picker(
    _view: &ManagerView,
    site: &Site,
    categories: &[Category],
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let site_id = site.id.clone();
    let current_title = site
        .category_id
        .as_deref()
        .unwrap_or(flick_builtins::web_favorite::model::DEFAULT_CATEGORY_ID)
        .to_string();
    let current_title = categories
        .iter()
        .find(|c| c.id == current_title)
        .map(|c| c.title.clone())
        .unwrap_or_else(|| "默认分类".to_string());
    // 菜单构建闭包是 `Fn`（每次展开都会调用），所以回调要能复制 —— 用 `Rc`
    // 包住已造好的 listener。
    let entries: Vec<MenuEntry> = categories
        .iter()
        .map(|category| {
            let target = category.id.clone();
            let site_id = site_id.clone();
            let handler: std::rc::Rc<MenuHandler> =
                std::rc::Rc::new(cx.listener(move |this, _event, _window, cx| {
                    let site_id = site_id.clone();
                    let target = target.clone();
                    this.commit(cx, move |data| {
                        let Some(site) = data.sites.iter_mut().find(|s| s.id == site_id)
                        else {
                            return Err("该网站已不存在".into());
                        };
                        site.category_id = Some(target);
                        Ok(())
                    });
                }));
            (category.title.clone(), handler)
        })
        .collect();
    Button::new(format!("web-favorite-category-{site_id}"))
        .small()
        .outline()
        .rounded(px(8.0))
        .label(format!("分类：{current_title}"))
        .dropdown_menu(move |mut menu, _window, _cx| {
            for (title, handler) in entries.clone() {
                menu = menu.item(
                    PopupMenuItem::new(title)
                        .on_click(move |event, window, cx| handler(event, window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}

/// 新增网站的表单。
fn add_site_row(
    view: &mut ManagerView,
    categories: &[Category],
    window: &mut Window,
    cx: &mut Context<ManagerView>,
) -> AnyElement {
    let palette = view.palette;
    let title_input = view.new_draft("site-title", window, cx);
    let home_input = view.new_draft("site-home", window, cx);
    let search_input = view.new_draft("site-search", window, cx);
    let default_category = categories
        .first()
        .map(|c| c.id.clone())
        .unwrap_or_else(|| {
            flick_builtins::web_favorite::model::DEFAULT_CATEGORY_ID.to_string()
        });
    // 暂存图标预览 + 选择按钮（先存运行目录，添加时转正）。
    let staged_icon = view
        .staged_icons
        .get("draft-site")
        .map(|path| flick_domain::IconRef::Path(path.display().to_string()));
    let pick_button = Button::new("web-favorite-stage-site-icon")
        .small()
        .outline()
        .rounded(px(8.0))
        .label("选择图标")
        .on_click(cx.listener(move |this, _event, _window, cx| {
            this.stage_picked_icon("draft-site", cx);
        }));
    card(&palette)
        .child(txt("新增网站", 12.0, palette.text))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(staged_icon
                    .as_ref()
                    .map(|icon| icon_view(icon, ICON_SIZE))
                    .unwrap_or_else(|| {
                        div().w(px(ICON_SIZE)).h(px(ICON_SIZE)).into_any_element()
                    }))
                .child(pick_button)
                .child(view.site_input_box(&title_input, Some(140.0)))
                .child(view.site_input_box(&home_input, Some(260.0))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(txt("站内搜索", 11.0, palette.muted))
                .child(view.site_input_box(&search_input, None)),
        )
        .child(
            Button::new("web-favorite-add-site")
                .small()
                .outline()
                .rounded(px(8.0))
                .label("添加")
                .on_click(cx.listener(move |this, _event, window, cx| {
                    let title = this.draft_text("site-title", cx);
                    let home = this.draft_text("site-home", cx);
                    let search = this.draft_text("site-search", cx);
                    if title.is_empty() || home.is_empty() {
                        this.notice = Some("名称与首页地址都要填".into());
                        cx.notify();
                        return;
                    }
                    let category_id = default_category.clone();
                    let search = if search.is_empty() { None } else { Some(search) };
                    let id = new_id("site");
                    // 暂存图标先转正；失败则中止添加（表单保留可重试）。
                    let icon = match this.commit_staged_icon("draft-site", &id) {
                        Ok(Some(file)) => Icon::Custom { file },
                        Ok(None) => Icon::Template,
                        Err(reason) => {
                            this.notice = Some(reason);
                            cx.notify();
                            return;
                        }
                    };
                    this.commit(cx, move |data| {
                        data.sites.push(Site {
                            id,
                            title,
                            home,
                            search,
                            icon,
                            category_id: Some(category_id),
                            builtin: false,
                        });
                        Ok(())
                    });
                    this.discard_staged_icon("draft-site");
                    this.clear_drafts(&["site-title", "site-home", "site-search"], window, cx);
                })),
        )
        .into_any_element()
}

