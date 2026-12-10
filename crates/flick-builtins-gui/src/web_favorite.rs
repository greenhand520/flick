//! 「网页收藏」插件的管理界面（原生自绘 Surface，基于 gpui-kit）。
//!
//! 这个 Surface 是插件登记的 `settings_surface`：设置页里「打开设置界面」
//! 按钮、以及搜索里的「网页收藏」动作（`flick.builtin.web_favorite.open`）
//! 都打开它。界面上直接管理插件自管的全部数据——搜索引擎、分类、网站，以及
//! 各自的图标；保存即写宿主存储（`PluginDataStore`），搜索侧立刻可见。
//!
//! 数据来自 `flick_builtins::web_favorite::shared_slot()`：插件注册时
//! 就是同一份进程级槽位，因此这里读写的正是搜索结果用的数据。

use std::sync::Arc;

use flick_builtins::web_favorite::icon_store;
use flick_builtins::web_favorite::model::{
    AppData, Category, DEFAULT_CATEGORY_ID, Engine, Icon, RESIDENT_LIMIT, Site,
};
use flick_builtins::web_favorite::{PLUGIN_ID, SETTINGS_SURFACE_ID, Store, StoreSlot, config, shared_slot};
use flick_domain::IconRef;
use flick_ui::col;
use flick_ui::native::{
    NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, NativeSurfaceRegistry,
};
use gpui_kit::component::Size;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// 由 RGBA 四元组构成的颜色别名。
type Rgba8 = (u8, u8, u8, u8);

/// 下拉菜单项的回调：`cx.listener` 造出来的闭包，签名固定。
///
/// 菜单构建闭包是 `Fn`（每次展开都会重新调用），回调必须可复制，
/// 所以统一用 [`std::rc::Rc`] 包一层。
type MenuHandler = dyn Fn(&ClickEvent, &mut Window, &mut App);

/// 一个下拉菜单项：标题 + 回调。
type MenuEntry = (String, std::rc::Rc<MenuHandler>);

/// 管理界面的分页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// 搜索引擎。
    Engines,
    /// 收藏的网站（按分类分组）。
    Sites,
    /// 分类管理。
    Categories,
}

impl Tab {
    /// 分页胶囊上的文字。
    fn label(self) -> &'static str {
        match self {
            Self::Engines => "搜索引擎",
            Self::Sites => "网站",
            Self::Categories => "分类",
        }
    }

    /// 全部分页，按展示顺序。
    const ALL: [Self; 3] = [Self::Engines, Self::Sites, Self::Categories];
}

/// 语义配色面板（与 Emoji 插件保持一致）。
#[derive(Clone, Copy)]
struct Palette {
    /// 页面背景。
    bg: Rgba8,
    /// 卡片背景。
    card: Rgba8,
    /// 主文本色。
    text: Rgba8,
    /// 次要文本色。
    muted: Rgba8,
    /// 边框色。
    border: Rgba8,
    /// 强调色。
    accent: Rgba8,
}

impl Palette {
    /// 从宿主主题快照生成语义色板。
    fn from_snapshot(snapshot: &flick_domain::theme::ThemeSnapshot) -> Self {
        let palette = snapshot.palette();
        let color = |value: flick_domain::theme::ThemeColor| (value.r, value.g, value.b, value.a);
        Self {
            bg: color(palette.panel_bg),
            card: color(palette.surface),
            text: color(palette.text),
            muted: color(palette.text_muted),
            border: color(palette.border),
            accent: color(palette.accent),
        }
    }
}

/// 探测系统实际安装的 UI 无衬线字体族（Linux 上没有 `.SystemUIFont` 别名）。
fn ui_font_family() -> &'static str {
    static FONT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", "sans-serif"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                text.split(',')
                    .next()
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| "Noto Sans CJK SC".to_string())
    })
}

/// 创建文本标签。
fn txt(s: impl Into<String>, size: f32, color: Rgba8) -> Label {
    Label::new(s.into())
        .font_family(ui_font_family())
        .text_size(px(size))
        .text_color(col(color))
}

/// 标准卡片容器。
fn card(p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(14.0))
        .bg(col(p.card))
        .border_1()
        .border_color(col(p.border))
}

/// 把 RGBA 四元组转成 gpui-kit 的 Hsla（供 gpui-component 组件用）。
fn rgba_to_hsla(color: Rgba8) -> gpui_kit::Hsla {
    gpui_kit::Rgba {
        r: color.0 as f32 / 255.0,
        g: color.1 as f32 / 255.0,
        b: color.2 as f32 / 255.0,
        a: color.3 as f32 / 255.0,
    }
    .into()
}

/// 把宿主主题快照同步到 gpui-component 的全局 Theme。
///
/// 独立 Surface 窗口不在面板窗口里，`ThemeChanged` 广播时宿主只刷新了
/// 它自己的全局 Theme；gpui-component 组件（输入框、按钮、开关、下拉）
/// 的颜色从这份全局 Theme 读取，插件视图在 `apply_theme_snapshot`
/// 回调里再同步一次，组件颜色才能跟着主题切换。
fn sync_component_theme(snapshot: &flick_domain::theme::ThemeSnapshot, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode as KitMode};

    let palette = snapshot.palette();
    let mode = match snapshot.mode {
        flick_domain::ThemeMode::Dark => KitMode::Dark,
        flick_domain::ThemeMode::Light => KitMode::Light,
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        let color = |value: flick_domain::theme::ThemeColor| rgba_to_hsla((value.r, value.g, value.b, value.a));
        theme.colors.popover = color(palette.panel_bg);
        theme.colors.popover_foreground = color(palette.text);
        theme.colors.accent = color(palette.accent);
        theme.colors.accent_foreground = color(palette.accent_fg);
        theme.radius = gpui_kit::px(snapshot.pack.radii.button);
        theme.font_family = ui_font_family().into();
    });
}

/// 图标展示尺寸（逻辑像素）。
const ICON_SIZE: f32 = 22.0;

/// 渲染一个图标：内联 SVG 或位图文件。
fn icon_view(icon: &IconRef, size: f32) -> AnyElement {
    match icon {
        IconRef::Svg(text) => {
            let bytes = text.as_bytes().to_vec();
            img(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
                .w(px(size))
                .h(px(size))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        }
        IconRef::Path(path) => {
            if is_raster(path) {
                img(std::path::PathBuf::from(path))
                    .w(px(size))
                    .h(px(size))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else if let Ok(bytes) = std::fs::read(path) {
                img(Arc::new(Image::from_bytes(ImageFormat::Svg, bytes)))
                    .w(px(size))
                    .h(px(size))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div().w(px(size)).h(px(size)).into_any_element()
            }
        }
    }
}

/// 按扩展名判断是否位图文件。
fn is_raster(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ["png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "tif", "tiff"]
        .iter()
        .any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// 管理界面视图。
struct ManagerView {
    /// 语义配色。
    palette: Palette,
    /// 共享数据槽位。
    slot: Arc<StoreSlot>,
    /// 当前分页。
    tab: Tab,
    /// 新增表单是否展开（右上角「新增」按钮切换）。
    adding: bool,
    /// 底部提示（保存结果 / 校验失败原因）。
    notice: Option<String>,
    /// 每行的文本输入控件缓存（`kind:id:field` → 输入实体）。
    inputs: std::collections::HashMap<String, Entity<InputState>>,
    /// 输入订阅，随视图一起释放。
    _subscriptions: Vec<Subscription>,
}

impl ManagerView {
    /// 构造视图。
    fn new(palette: Palette, slot: Arc<StoreSlot>) -> Self {
        Self {
            palette,
            slot,
            tab: Tab::Engines,
            adding: false,
            notice: None,
            inputs: std::collections::HashMap::new(),
            _subscriptions: Vec::new(),
        }
    }

    /// 当前数据快照存储。
    fn store(&self) -> Arc<Store> {
        self.slot.get()
    }

    /// 图标目录；没有（宿主未注入数据目录）时图标回退模板。
    fn icons_dir(&self) -> Option<std::path::PathBuf> {
        self.slot.icons_dir()
    }

    /// 读取数据（只读回调）。
    fn read<R>(&self, reader: impl FnOnce(&AppData) -> R) -> R {
        self.store().with(reader)
    }

    /// 提交一次修改；失败时把原因显示在提示区。
    fn commit(&mut self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut AppData) -> Result<(), String>) {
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
    fn field(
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

    /// 渲染文本输入框：底色与卡片一致，只留边框区分。
    fn input_box(&self, input: &Entity<InputState>, width: Option<f32>) -> AnyElement {
        let mut element = Input::new(input)
            .appearance(false)
            .rounded(px(8.0))
            .border_1()
            .border_color(col(self.palette.border))
            .bg(col(self.palette.card))
            .px(px(8.0))
            .with_size(Size::Small);
        if let Some(width) = width {
            element = element.w(px(width));
        }
        element.into_any_element()
    }

    /// 渲染一个分页胶囊。
    fn tab_chip(&self, tab: Tab, cx: &mut Context<Self>) -> AnyElement {
        let active = self.tab == tab;
        div()
            .id(format!("web-favorite-tab-{:?}", tab))
            .flex()
            .items_center()
            .justify_center()
            .w(px(84.0))
            .py(px(5.0))
            .rounded(px(9.0))
            .bg(col(if active { self.palette.card } else { self.palette.bg }))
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
    fn icon_controls(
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
        let mut row = div().flex().items_center().gap(px(6.0)).child(
            Button::new(format!("web-favorite-pick-{slot_id}"))
                .small()
                .outline()
                .rounded(px(8.0))
                .label("选择图标")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.pick_icon(pick_slot.clone(), pick_apply.clone(), cx);
                })),
        );
        if has_custom {
            row = row.child(
                Button::new(format!("web-favorite-reset-{slot_id}"))
                    .small()
                    .outline()
                    .rounded(px(8.0))
                    .label("恢复模板")
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        let apply = reset_apply.clone();
                        this.commit(cx, move |data| apply(data, Icon::Template));
                    })),
            );
        }
        // 图标目录不存在时提示（不阻断其它编辑）。
        if icons_dir.is_none() {
            row = row.child(txt("宿主未提供数据目录，无法保存自定义图标", 11.0, self.palette.muted));
        }
        row.into_any_element()
    }

    /// 打开文件选择器挑一个图标文件并复制进插件图标目录。
    fn pick_icon(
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

    /// 渲染搜索引擎分页。
    fn render_engines(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let resident_count = self.read(|data| data.resident_count());
        let engines: Vec<Engine> = self.read(|data| data.engines.clone());
        let mut list = div().flex().flex_col().gap(px(10.0));

        for engine in engines {
            let id = engine.id.clone();
            let title_input = {
                let apply_id = id.clone();
                self.field(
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
                self.field(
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
                self.field(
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
                    .child(txt("内置", 11.0, self.palette.muted))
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

            let icon_controls = self.icon_controls(format!("engine-{id}"), &engine.icon, apply_icon, cx);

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
                            .child(self.input_box(&title_input, Some(140.0)))
                            .child(txt("关键词", 11.0, palette.muted))
                            .child(self.input_box(&keywords_input, Some(140.0)))
                            .child(delete_button),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(txt("模板", 11.0, palette.muted))
                            .child(self.input_box(&template_input, None)),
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
            .when(self.adding, |column| {
                column.child(self.add_engine_row(window, cx))
            })
            .child(list)
            .into_any_element()
    }

    /// 新增搜索引擎的表单行。
    fn add_engine_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let name_input = self.new_draft("engine-title", window, cx);
        let keyword_input = self.new_draft("engine-keyword", window, cx);
        let template_input = self.new_draft("engine-template", window, cx);
        card(&palette)
            .child(txt("新增搜索引擎", 12.0, palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.input_box(&name_input, Some(140.0)))
                    .child(self.input_box(&keyword_input, Some(140.0)))
                    .child(self.input_box(&template_input, None)),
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

    /// 渲染网站分页（按分类分组）。
    fn render_sites(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let icons_dir = self.icons_dir();
        let (sites, categories, default_id) = self.read(|data| {
            (
                data.sites.clone(),
                data.categories.clone(),
                data.default_category_id().to_string(),
            )
        });
        let mut list = div().flex().flex_col().gap(px(12.0));

        // 顶部「新增」按钮：点击展开新增网站表单。
        let header = div().flex().items_center().justify_between().child(
            Button::new(SharedString::from("web-favorite-add-toggle-site"))
                .small()
                .outline()
                .rounded(px(8.0))
                .label("新增")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.adding = !this.adding;
                    cx.notify();
                })),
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
            let mut group = card(&palette)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon_view(
                            &config::category_icon(category, icons_dir.as_deref()),
                            ICON_SIZE,
                        ))
                        .child(txt(
                            format!("{}（{}）", category.title, in_category.len()),
                            12.0,
                            palette.text,
                        )),
                );
            if in_category.is_empty() {
                group = group.child(txt("该分类下还没有网站", 11.0, palette.muted));
            }
            for site in in_category {
                group = group.child(self.site_row(&site, &categories, window, cx));
            }
            list = list.child(group);
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .w_full()
            .child(header)
            .when(self.adding, |column| {
                column.child(self.add_site_row(&categories, window, cx))
            })
            .child(list)
            .into_any_element()
    }

    /// 单行网站编辑。
    fn site_row(
        &mut self,
        site: &Site,
        categories: &[Category],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let id = site.id.clone();
        let icon = config::site_icon(site, self.icons_dir().as_deref());

        let title_input = {
            let apply_id = id.clone();
            self.field(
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
            self.field(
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
            self.field(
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
        let icon_controls = self.icon_controls(format!("site-{id}"), &site.icon, apply_icon, cx);

        let category_controls = self.category_picker(site, categories, cx);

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
                    .child(self.input_box(&title_input, Some(140.0)))
                    .child(txt("首页", 11.0, palette.muted))
                    .child(self.input_box(&home_input, Some(220.0))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(txt("站内搜索", 11.0, palette.muted))
                    .child(self.input_box(&search_input, None)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(category_controls)
                    .child(icon_controls)
                    .child(delete_button),
            )
            .into_any_element()
    }

    /// 网站的分类选择：点按钮弹出分类菜单。
    ///
    /// 菜单项的回调必须 `'static`，而 `cx` 是借用来的，所以每个选项的
    /// listener 在进菜单构建闭包**之前**就用 `cx.listener` 造好（它只捕获
    /// `WeakEntity` 与自有数据），构建闭包只搬运这些已造好的回调。
    fn category_picker(
        &self,
        site: &Site,
        categories: &[Category],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let site_id = site.id.clone();
        let current_title = site
            .category_id
            .as_deref()
            .unwrap_or(DEFAULT_CATEGORY_ID)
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
        &mut self,
        categories: &[Category],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let title_input = self.new_draft("site-title", window, cx);
        let home_input = self.new_draft("site-home", window, cx);
        let search_input = self.new_draft("site-search", window, cx);
        let default_category = categories
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_else(|| DEFAULT_CATEGORY_ID.to_string());
        card(&palette)
            .child(txt("新增网站", 12.0, palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.input_box(&title_input, Some(140.0)))
                    .child(self.input_box(&home_input, Some(260.0)))
                    .child(self.input_box(&search_input, None)),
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
                        this.commit(cx, move |data| {
                            data.sites.push(Site {
                                id,
                                title,
                                home,
                                search,
                                icon: Icon::Template,
                                category_id: Some(category_id),
                                builtin: false,
                            });
                            Ok(())
                        });
                        this.clear_drafts(&["site-title", "site-home", "site-search"], window, cx);
                    })),
            )
            .into_any_element()
    }

    /// 渲染分类分页。
    fn render_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let icons_dir = self.icons_dir();
        let (categories, sites) = self.read(|data| (data.categories.clone(), data.sites.clone()));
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
                self.field(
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
            let icon_controls = self.icon_controls(format!("category-{id}"), &category.icon, apply_icon, cx);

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
                            .child(self.input_box(&title_input, Some(160.0)))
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

        // 顶部「新增」按钮：点击展开新增分类表单。
        let header = div().flex().items_center().justify_between().child(
            Button::new(SharedString::from("web-favorite-add-toggle-category"))
                .small()
                .outline()
                .rounded(px(8.0))
                .label("新增")
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.adding = !this.adding;
                    cx.notify();
                })),
        );

        let draft = self.new_draft("category-title", window, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .w_full()
            .child(header)
            .when(self.adding, |column| {
                column.child(
                    card(&palette)
                        .child(txt("新增分类", 12.0, palette.text))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(self.input_box(&draft, Some(160.0)))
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
                                                this.commit(cx, move |data| {
                                                    data.categories.push(Category {
                                                        id,
                                                        title,
                                                        icon: Icon::Template,
                                                        builtin: false,
                                                    });
                                                    Ok(())
                                                });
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

    /// 取得（或懒建）一个「新增表单」用的输入控件。
    fn new_draft(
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
    fn draft_text(&self, key: &str, cx: &Context<Self>) -> String {
        self.inputs
            .get(&format!("draft:{key}"))
            .map(|input| input.read(cx).value().trim().to_string())
            .unwrap_or_default()
    }

    /// 清空新增表单。
    fn clear_drafts(&mut self, keys: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        for key in keys {
            if let Some(input) = self.inputs.get(&format!("draft:{key}")).cloned() {
                input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
            }
        }
    }

    /// 丢弃某条目的全部输入缓存（删除条目后调用，避免 id 复用串数据）。
    fn forget_inputs(&mut self, kind: &str, id: &str) {
        let prefix = format!("{kind}:{id}:");
        self.inputs.retain(|key, _| !key.starts_with(&prefix));
    }
}

/// 生成新条目的 id：`<kind>-<时间戳后缀>`，避免引入额外依赖。
fn new_id(kind: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{kind}-{}", nanos % 1_000_000_000)
}

/// 解析关键词输入：按空白切分并校验每个词。
///
/// 关键词用于触发匹配，不能包含符号或空格（词内出现符号直接拒绝，
/// 让提示区告知用户），返回 `Err` 说明原因。
fn parse_keywords(text: &str) -> Result<Vec<String>, String> {
    let keywords: Vec<String> = text
        .split_whitespace()
        .map(|word| word.to_string())
        .collect();
    if keywords.is_empty() {
        return Err("至少保留一个关键词".into());
    }
    for word in &keywords {
        if !word.chars().all(|ch| ch.is_alphanumeric()) {
            return Err(format!("关键词「{word}」不能包含符号或空格（仅限字母/数字）"));
        }
    }
    Ok(keywords)
}

impl Render for ManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let body = match self.tab {
            Tab::Engines => self.render_engines(window, cx),
            Tab::Sites => self.render_sites(window, cx),
            Tab::Categories => self.render_categories(window, cx),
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

/// 管理界面工厂。
struct ManagerFactory;

impl NativeSurfaceFactory for ManagerFactory {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface {
        // 创建时同步一次 gpui-component 全局 Theme，保证首帧组件配色正确
        //（宿主可能从未切过主题，全局 Theme 还停在默认值）。
        sync_component_theme(init.theme_snapshot, cx);
        let palette = Palette::from_snapshot(init.theme_snapshot);
        let entity = cx.new(|_cx| ManagerView::new(palette, shared_slot()));
        let weak = entity.downgrade();
        let mut surface = NativeSurface::new(entity.into(), None);
        surface.apply_theme_snapshot = Some(Box::new(move |cx, theme, _style| {
            // 先同步 gpui-component 全局 Theme（组件底色/强调色随主题走），
            // 再刷新自己的调色板。
            sync_component_theme(theme, cx);
            let palette = Palette::from_snapshot(theme);
            let _ = weak.update(cx, |this, cx| {
                this.palette = palette;
                cx.notify();
            });
        }));
        surface
    }
}

/// 注册管理界面（`settings_surface: true`，设置页会出现「打开设置界面」）。
pub fn register(registry: &mut NativeSurfaceRegistry) {
    registry.register(
        PLUGIN_ID,
        SETTINGS_SURFACE_ID,
        flick_domain::NativeSurfaceMeta {
            title: "网页收藏".into(),
            kind: flick_domain::SurfaceKind::Panel,
            placement: flick_domain::SurfacePlacement::BelowSearchBox,
            needs_search: false,
            search_placeholder: None,
            geometry: None,
            settings_surface: true,
        },
        Arc::new(ManagerFactory),
    );
}
