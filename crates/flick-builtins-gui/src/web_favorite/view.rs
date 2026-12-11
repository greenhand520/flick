//! `ManagerView`：管理界面视图的状态、数据读写与 `Render` 入口。
//!
//! 本文件只保留「视图是什么、能做什么」：状态字段、构造、数据读写
//! （`read`/`commit`/`field`）、通用控件（输入框、分页胶囊、图标选择）、
//! 新增表单的草稿管理，以及 `Render` 分发。
//! **三个分页的布局实现拆到同目录的 `render.rs`**，`render` 只负责分发。

use std::sync::Arc;

use flick_builtins::web_favorite::icon_store;
use flick_builtins::web_favorite::model::{AppData, Icon};
use flick_builtins::web_favorite::{Store, StoreSlot};
use flick_plugin_ui_gpui::col;
use gpui_kit::component::Sizable;
use gpui_kit::component::Size;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::common::{Palette, Tab, txt};
use crate::web_favorite::view_categories::render_categories;
use crate::web_favorite::view_engines::render_engines;
use crate::web_favorite::view_sites::render_sites;

/// 管理界面视图。
pub(super) struct ManagerView {
    /// 语义配色。
    pub(super) palette: Palette,
    /// 共享数据槽位。
    pub(super) slot: Arc<StoreSlot>,
    /// 当前分页。
    pub(super) tab: Tab,
    /// 新增表单是否展开（右上角「新增」按钮切换）。
    pub(super) adding: bool,
    /// 底部提示（保存结果 / 校验失败原因）。
    pub(super) notice: Option<String>,
    /// 每行的文本输入控件缓存（`kind:id:field` / `draft:key` → 输入实体）。
    pub(super) inputs: std::collections::HashMap<String, Entity<InputState>>,
    /// 新增表单暂存的图标：暂存键（`draft-engine` 等）→ 暂存文件绝对路径。
    ///
    /// 暂存文件在运行目录（`<tmp>/icons/`），点「添加」时才转正进数据目录；
    /// 收起表单（取消）时丢弃。
    pub(super) staged_icons: std::collections::HashMap<String, std::path::PathBuf>,
    /// 网站分页里分类卡的手动折叠覆盖：分类 id → 是否收起。
    ///
    /// 网站数达到 [`COLLAPSE_THRESHOLD`] 的分类**默认收起**；点击分类卡
    /// 头部翻转并记入这里，此后按用户的选择走（三态：默认收起/手动展开/
    /// 手动收起）。
    pub(super) collapsed_categories: std::collections::HashMap<String, bool>,
    /// 正在等待二次确认的删除按钮（「种类:id」，如 `engine:google`）。
    ///
    /// 首次点击「删除」只进入待确认状态（按钮变红色「确认删除」+旁
    /// 边「取消」）；再点一次才真正删除。任何其它交互（切换分页、
    /// 点其它删除按钮）都会清掉这个状态。
    pub(super) confirming_delete: Option<String>,
    /// 输入订阅，随视图一起释放。
    pub(super) _subscriptions: Vec<Subscription>,
}

/// 网站数达到该值的分类默认收起（点击卡片头部可展开）。
pub(super) const COLLAPSE_THRESHOLD: usize = 5;

impl ManagerView {
    /// 构造视图。
    pub(super) fn new(palette: Palette, slot: Arc<StoreSlot>) -> Self {
        Self {
            palette,
            slot,
            tab: Tab::Engines,
            adding: false,
            notice: None,
            inputs: std::collections::HashMap::new(),
            staged_icons: std::collections::HashMap::new(),
            collapsed_categories: std::collections::HashMap::new(),
            confirming_delete: None,
            _subscriptions: Vec::new(),
        }
    }

    /// 当前数据快照存储。
    pub(super) fn store(&self) -> Arc<Store> {
        self.slot.get()
    }

    /// 图标目录；没有（宿主未注入数据目录）时图标回退模板。
    pub(super) fn icons_dir(&self) -> Option<std::path::PathBuf> {
        self.slot.icons_dir()
    }

    /// 新增表单暂存图标的目录（运行目录下）；没有时暂存不可用。
    pub(super) fn tmp_icons_dir(&self) -> Option<std::path::PathBuf> {
        self.slot.tmp_icons_dir()
    }

    /// 读取数据（只读回调）。
    pub(super) fn read<R>(&self, reader: impl FnOnce(&AppData) -> R) -> R {
        self.store().with(reader)
    }

    /// 提交一次修改；失败时把原因显示在提示区。
    pub(super) fn commit(
        &mut self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut AppData) -> Result<(), String>,
    ) {
        match self.store().update(mutate) {
            Ok(()) => {
                self.notice = None;
                cx.notify();
            }
            Err(reason) => {
                self.notice = Some(reason);
                cx.notify();
            }
        }
    }

    /// 取得（或懒建）某行某字段的文本输入。
    ///
    /// 输入变化时把文本写回数据——只在焦点离开时才落库会丢改动，所以这里
    /// 每次 `InputEvent::Change` 都提交（数据量小，写库是内存 + 一次 SQLite
    /// upsert）。
    pub(super) fn field(
        &mut self,
        key: String,
        initial: &str,
        apply: impl Fn(&mut AppData, String) -> Result<(), String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.inputs.get(&key).cloned() {
            return input;
        }
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial.to_string(), window, cx);
            state
        });
        let sub = cx.subscribe_in(&input, window, move |this, state, event, _window, cx| {
            if let InputEvent::Change = event {
                let text = state.read(cx).value().to_string();
                match this.store().update(|data| apply(data, text)) {
                    Ok(()) => {
                        this.notice = None;
                        cx.notify();
                    }
                    Err(reason) => {
                        this.notice = Some(reason);
                        cx.notify();
                    }
                }
            }
        });
        self._subscriptions.push(sub);
        self.inputs.insert(key, input.clone());
        input
    }

    /// 渲染文本输入框：底色与所在容器背景一致，只用边框区分。
    ///
    /// 引擎卡片背景是 `card`（边框用页面背景色 `bg`，比卡片浅/深一档刚好
    /// 浮出来）；网站行背景是 `bg`（边框用外围分组卡片色 `card`）。
    /// 核心诉求：输入框与背景同色，靠边框区分。
    ///
    /// 垂直居中：`Input` 默认 `Rems(1.25)` 行高 + 组件主题的中文字体
    /// 度量（上升 1.16em/下降 0.29em）在 14px 文字下字形块约 20.3px，
    /// 会顶出行盒并在 24px 高的框里偏上/偏下漂移。这里用绝对像素
    /// 覆盖：行高 20px、框高 26px（20 + 上下 padding 2×2 + 边框 1×2），
    /// 文字块严格居中（`refine_style` 最后应用，可覆盖组件默认）。
    pub(super) fn input_box(
        &self,
        input: &Entity<InputState>,
        width: Option<f32>,
        border: (u8, u8, u8, u8),
    ) -> AnyElement {
        let mut element = Input::new(input)
            .appearance(false)
            .rounded(px(8.0))
            .border_1()
            .border_color(col(border))
            .bg(col(self.palette.card))
            .px(px(8.0))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .h(px(26.0))
            .with_size(Size::Medium);
        if let Some(width) = width {
            element = element.w(px(width));
        }
        element.into_any_element()
    }

    /// 统一的小按钮样式：与 [`Self::input_box`] 相同的垂直居中修正。
    ///
    /// `Button`（`Size::Small`）默认高 24px、行高 `relative(1.25)`×14px
    /// = 17.5px，中文字形块约 18.5px 又顶出行盒——和输入框同一个漂移
    /// 问题（「选择图标」「分类」按钮文字不居中的原因）。调用方通过
    /// `styled` 闭包继续叠自己的配色；行高 20px + 高 26px 让文字块
    /// 严格居中。**本视图所有按钮都必须走这里**，否则行内混排时高度
    /// 不齐（26px 输入框 vs 24px 按钮）。
    pub(super) fn small_button(
        &self,
        id: SharedString,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        styled: impl FnOnce(Button) -> Button,
    ) -> AnyElement {
        styled(
            Button::new(id)
                .small()
                .rounded(px(8.0))
                .line_height(px(20.0))
                .h(px(26.0))
                .label(label)
                .on_click(cx.listener(on_click)),
        )
        .into_any_element()
    }

    /// 引擎卡片内的输入框：底色 = 卡片色，边框 = 页面背景色。
    pub(super) fn engine_input_box(
        &self,
        input: &Entity<InputState>,
        width: Option<f32>,
    ) -> AnyElement {
        self.input_box(input, width, self.palette.bg)
    }

    /// 网站行内的输入框：底色 = 页面背景色（与行容器一致），边框 = 外围
    /// 分组卡片色。
    pub(super) fn site_input_box(
        &self,
        input: &Entity<InputState>,
        width: Option<f32>,
    ) -> AnyElement {
        self.input_box(input, width, self.palette.card)
    }

    /// 渲染一个分页胶囊。
    pub(super) fn tab_chip(&self, tab: Tab, cx: &mut Context<Self>) -> AnyElement {
        let active = self.tab == tab;
        div()
            .id(format!("web-favorite-tab-{:?}", tab))
            .flex()
            .items_center()
            .justify_center()
            .w(px(84.0))
            .py(px(5.0))
            .rounded(px(9.0))
            .bg(col(if active {
                self.palette.card
            } else {
                self.palette.bg
            }))
            .border_1()
            .border_color(col(if active {
                self.palette.accent
            } else {
                self.palette.border
            }))
            .cursor_pointer()
            .hover(|style| style.opacity(0.88))
            .child(txt(
                tab.label(),
                12.0,
                if active {
                    self.palette.text
                } else {
                    self.palette.muted
                },
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _event, _window, cx| {
                    this.tab = tab;
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// 渲染图标选择与「恢复模板」两个按钮。
    ///
    /// `slot_id` 用于按钮元素 id；`apply` 把新的图标写回对应条目。
    pub(super) fn icon_controls(
        &self,
        slot_id: String,
        icon: &Icon,
        apply: impl Fn(&mut AppData, Icon) -> Result<(), String> + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_custom = matches!(icon, Icon::Custom { .. });
        let icons_dir = self.icons_dir();
        let pick_apply = apply.clone();
        let reset_apply = apply;
        let pick_slot = slot_id.clone();
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(self.small_button(
                SharedString::from(format!("web-favorite-pick-{slot_id}")),
                "选择图标",
                cx,
                {
                    let pick_slot = pick_slot.clone();
                    move |this, _event, _window, cx| {
                        this.pick_icon(pick_slot.clone(), pick_apply.clone(), cx);
                    }
                },
                |button| button.outline(),
            ));
        if has_custom {
            row = row.child(self.small_button(
                SharedString::from(format!("web-favorite-reset-{slot_id}")),
                "恢复模板",
                cx,
                move |this, _event, _window, cx| {
                    let apply = reset_apply.clone();
                    this.commit(cx, move |data| apply(data, Icon::Template));
                },
                |button| button.outline(),
            ));
        }
        // 图标目录不存在时提示（不阻断其它编辑）。
        if icons_dir.is_none() {
            row = row.child(txt(
                "宿主未提供数据目录，无法保存自定义图标",
                11.0,
                self.palette.muted,
            ));
        }
        row.into_any_element()
    }

    /// 打开文件选择器挑一个图标文件并复制进插件图标目录。
    pub(super) fn pick_icon(
        &mut self,
        slot_id: String,
        apply: impl Fn(&mut AppData, Icon) -> Result<(), String> + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(icons_dir) = self.icons_dir() else {
            self.notice = Some("宿主未提供数据目录，无法保存自定义图标".into());
            cx.notify();
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择图标文件（png / jpg / gif / webp / bmp / ico / svg）".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(error)) => {
                    let reason = format!("打开文件选择器失败：{error}");
                    let _ = this.update(cx, |this, cx| {
                        this.notice = Some(reason);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => None,
            };
            let Some(source) = picked else {
                return;
            };
            let result = icon_store::copy_icon(&icons_dir, &slot_id, &source);
            let _ = this.update(cx, |this, cx| match result {
                Ok(file) => this.commit(cx, move |data| apply(data, Icon::Custom { file })),
                Err(reason) => {
                    this.notice = Some(reason);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 打开文件选择器挑一个图标文件，**暂存**进运行目录（`<tmp>/icons/`）。
    ///
    /// 新条目还没有 id、也没确认要保存，直接写数据目录会留孤儿文件；先存
    /// 运行目录，点「添加」时由 [`Self::commit_staged_icon`] 转正。暂存键
    /// 固定（如 `draft-engine`），重复选择覆盖。
    pub(super) fn stage_picked_icon(&mut self, staging_id: &'static str, cx: &mut Context<Self>) {
        let Some(tmp_dir) = self.tmp_icons_dir() else {
            self.notice = Some("宿主未提供运行目录，无法暂存图标".into());
            cx.notify();
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择图标文件（png / jpg / gif / webp / bmp / ico / svg）".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(error)) => {
                    let reason = format!("打开文件选择器失败：{error}");
                    let _ = this.update(cx, |this, cx| {
                        this.notice = Some(reason);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => None,
            };
            let Some(source) = picked else {
                return;
            };
            let result = icon_store::stage_icon(&tmp_dir, staging_id, &source);
            let _ = this.update(cx, |this, cx| match result {
                Ok(staged) => {
                    this.staged_icons
                        .insert(staging_id.to_string(), std::path::PathBuf::from(staged));
                    cx.notify();
                }
                Err(reason) => {
                    this.notice = Some(reason);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 把暂存图标转正进数据目录（点「添加」时调用），返回正式文件名。
    ///
    /// 新条目 id 已生成（`new_id`）；转正失败时返回错误文案（添加流程
    /// 中止，暂存文件保留待重试）。没有暂存图标返回 `Ok(None)`（用模板）。
    pub(super) fn commit_staged_icon(
        &self,
        staging_id: &str,
        entry_id: &str,
    ) -> Result<Option<String>, String> {
        let Some(staged) = self.staged_icons.get(staging_id) else {
            return Ok(None);
        };
        let Some(icons_dir) = self.icons_dir() else {
            return Err("宿主未提供数据目录，无法保存自定义图标".into());
        };
        icon_store::commit_staged(&icons_dir, entry_id, staged).map(Some)
    }

    /// 丢弃某个新增表单的暂存图标（收起表单/取消时调用）。
    pub(super) fn discard_staged_icon(&mut self, staging_id: &str) {
        if let Some(staged) = self.staged_icons.remove(staging_id) {
            icon_store::discard_staged(&staged);
        }
    }

    /// 收起新增表单：清草稿、丢暂存图标（三个分页的「取消」共用）。
    pub(super) fn collapse_adding(&mut self) {
        let ids: Vec<String> = self.staged_icons.keys().cloned().collect();
        for id in ids {
            self.discard_staged_icon(&id);
        }
        self.adding = false;
    }

    /// 取得（或懒建）一个「新增表单」用的输入控件。
    pub(super) fn new_draft(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let cache_key = format!("draft:{key}");
        if let Some(input) = self.inputs.get(&cache_key).cloned() {
            return input;
        }
        let placeholder = match key {
            "engine-title" => "名称",
            "engine-keyword" => "关键词（空格分隔）",
            "engine-template" => "搜索模板，含 {query}",
            "site-title" => "名称",
            "site-home" => "首页地址",
            "site-search" => "站内搜索模板（可空）",
            "category-title" => "分类名称",
            _ => "",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self.inputs.insert(cache_key, input.clone());
        input
    }

    /// 读取某个新增表单当前文本。
    pub(super) fn draft_text(&self, key: &str, cx: &Context<Self>) -> String {
        self.inputs
            .get(&format!("draft:{key}"))
            .map(|input| input.read(cx).value().trim().to_string())
            .unwrap_or_default()
    }

    /// 清空新增表单。
    pub(super) fn clear_drafts(
        &mut self,
        keys: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for key in keys {
            if let Some(input) = self.inputs.get(&format!("draft:{key}")).cloned() {
                input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
            }
        }
    }

    /// 丢弃某条目的全部输入缓存（删除条目后调用，避免 id 复用串数据）。
    pub(super) fn forget_inputs(&mut self, kind: &str, id: &str) {
        let prefix = format!("{kind}:{id}:");
        self.inputs.retain(|key, _| !key.starts_with(&prefix));
    }

    /// 渲染删除按钮（两段式确认）。
    ///
    /// 首次点击只把 `confirming_delete` 指到这一行（`kind:id`），按钮变成
    /// 红色「确认删除」，旁边多一个「取消」；再点一次执行 `delete`（删
    /// 数据 + 清确认状态）。点其它行删除、切分页都会重置确认状态。
    /// danger 变体的红来自组件主题（确认态红底白字更醒目；outline 态
    /// 红字红边）。
    pub(super) fn delete_button(
        &mut self,
        kind: &str,
        id: &str,
        cx: &mut Context<Self>,
        delete: impl Fn(&mut AppData) -> Result<(), String> + 'static,
    ) -> AnyElement {
        let kind = kind.to_string();
        let id = id.to_string();
        let key = format!("{kind}:{id}");
        let confirming = self.confirming_delete.as_deref() == Some(&key);
        if confirming {
            type DeleteFn = Box<dyn Fn(&mut AppData) -> Result<(), String>>;
            let delete: DeleteFn = Box::new(delete);
            let cancel_key = key.clone();
            let delete_for_confirm = std::rc::Rc::new(delete);
            let confirm = {
                let delete = delete_for_confirm.clone();
                let kind = kind.clone();
                let id = id.clone();
                move |this: &mut Self,
                      _event: &ClickEvent,
                      _window: &mut Window,
                      cx: &mut Context<Self>| {
                    this.confirming_delete = None;
                    let delete = delete.clone();
                    this.forget_inputs(&kind, &id);
                    this.commit(cx, move |data| delete(data));
                }
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(self.small_button(
                    SharedString::from(format!("web-favorite-confirm-delete-{kind}-{id}")),
                    "确认删除",
                    cx,
                    confirm,
                    |button| button.danger(),
                ))
                .child(self.small_button(
                    SharedString::from(format!("web-favorite-cancel-delete-{kind}-{id}")),
                    "取消",
                    cx,
                    move |this, _event, _window, cx| {
                        if this.confirming_delete.as_deref() == Some(cancel_key.as_str()) {
                            this.confirming_delete = None;
                        }
                        cx.notify();
                    },
                    |button| button.outline(),
                ))
                .into_any_element()
        } else {
            let arm_key = key;
            self.small_button(
                SharedString::from(format!("web-favorite-delete-{kind}-{id}")),
                "删除",
                cx,
                move |this, _event, _window, cx| {
                    this.confirming_delete = Some(arm_key.clone());
                    cx.notify();
                },
                |button| button.outline(),
            )
        }
    }
}

impl Render for ManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let body = match self.tab {
            Tab::Engines => render_engines(self, window, cx),
            Tab::Sites => render_sites(self, window, cx),
            Tab::Categories => render_categories(self, window, cx),
        };
        let tabs: Vec<AnyElement> = Tab::ALL
            .into_iter()
            .map(|tab| self.tab_chip(tab, cx))
            .collect();
        let notice = self.notice.clone();

        let mut root = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .w_full()
            .p(px(6.0))
            .bg(col(palette.bg))
            .child(div().flex().items_center().gap(px(8.0)).children(tabs))
            .child(body);
        if let Some(notice) = notice {
            root = root.child(
                div()
                    .rounded(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_1()
                    .border_color(col(palette.accent))
                    .child(txt(notice, 11.0, palette.accent)),
            );
        }
        root
    }
}
