//! 原生 Surface 内核：缓存的插件视图实体的生命周期、搜索同步与宿主出口。
//!
//! 由 [`super::surface_mode`] 在渲染 Surface 内容区时驱动；本文件不产出 UI 内容，
//! 只维护「面板视图持有的原生视图」与宿主（`NativeSurfaceHost`）之间的桥接：
//!
//! - 按会话缓存插件实体树（`(SurfaceSessionId, NativeSurface)`），会话切换即释放；
//! - 首次渲染时用注册表里的工厂创建视图，并把搜索框文本推给插件；
//! - 插件经宿主出口发起导航/返回/关闭/通知/尺寸/占位文字请求，统一转成
//!   `UiToHost` 消息或 `AppState` 变更。
//!
//! 本期主题切换不走这里：`PanelView::set_theme` 会把新主题推给已缓存的视图。

use super::PanelView;
use flick_plugin_protocol::SurfaceStyle;
use flick_plugin_ui_gpui::{NativeSurfaceInit, SurfaceSearchEvent};
use flick_plugin_ui_gpui::NativeSurfaceHost;
use gpui_kit::{App, Context, IntoElement};
use std::rc::Rc;

/// 尺寸请求回调：可能由插件在自己的 `render` 期间调用，必须推迟执行。
type ResizeFn = dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>);

/// 判断缓存的原生 Surface 视图是否已过期。
///
/// 过期条件：曾有缓存会话（`cached` 为 `Some`），但当前会话已关闭（`current` 为 `None`）
/// 或切换到了别的 Surface 会话。过期即应释放缓存，避免插件实体树随面板常驻内存。
pub(crate) fn native_slot_is_stale(
    cached: Option<flick_domain::SurfaceSessionId>,
    current: Option<flick_domain::SurfaceSessionId>,
) -> bool {
    matches!(cached, Some(cached) if Some(cached) != current)
}

impl PanelView {
    /// 解析并同步当前 Surface 会话对应的原生视图。
    ///
    /// 返回 `None` 表示宿主没注册原生工厂——此时的不可用提示由 `surface_mode.rs` 渲染。
    pub(super) fn resolve_native_surface(
        &mut self,
        style: &SurfaceStyle,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let open = self.app_state.panel.opened_surface()?.clone();
        let session = self.app_state.panel.surface_session();
        let plugin_id = open.plugin_id.clone()?;
        let factory = flick_plugin_ui_gpui::lookup_factory(
            &self.native_surfaces,
            &plugin_id,
            &open.surface_id,
        )?;

        // 缓存过期（Surface 已关闭或切换到别的 Surface）→ 先丢弃旧实体树。
        if native_slot_is_stale(self.native.as_ref().map(|(id, _)| *id), session) {
            self.release_native_surface();
        }

        let needs_create = match (&self.native, session) {
            (Some((existing, _)), Some(current)) => *existing != current,
            _ => true,
        };
        if needs_create {
            let dispatch = Rc::new(crate::view::deferred_host::DeferredHost::new(
                self.native_callbacks(session),
            ));
            self.native_host = Some(dispatch.clone());
            let host = dispatch as Rc<dyn flick_plugin_protocol::SurfaceHost>;
            let theme_snapshot =
                flick_domain::theme::ThemeSnapshot::builtin(self.app_state.theme.mode);
            let init = NativeSurfaceInit {
                plugin_id: &plugin_id,
                surface_id: &open.surface_id,
                params: &open.params,
                theme_snapshot: &theme_snapshot,
                style,
                host,
                data: self.app_state.plugin_data.clone(),
                from_plugin_id: open.from_plugin_id.as_deref(),
                from_surface_id: open.from_surface_id.as_deref(),
            };
            let created = factory.create(init, cx);
            if let Some(session) = session {
                self.native = Some((session, created));
            }
            crate::mem_trace("native_surface_created");
            self.native_search.clear();
        }

        let custom_requested = self.app_state.panel.surface_search();
        if custom_requested {
            // 先把搜索框挂到新视图上，再推初始文本：`with_search` 的接管状态
            // 要在第一条 `Changed` 之前就位。
            self.native_search_handler = self
                .native
                .as_ref()
                .is_some_and(|(_, native)| native.search.is_some());
        }

        self.sync_native_search(cx);
        // 插件在本帧渲染里排下的宿主调用，现在执行：此刻面板实体不再被借用。
        self.flush_native_calls(cx);
        let (_, native) = self.native.as_ref()?;
        Some(native.view.clone().into_any_element())
    }

    /// 构造插件访问宿主的出口：转成 `UiToHost` 消息或本视图内的状态变更。
    ///
    /// 面板内嵌形态没有独立 Surface 会话时（`session` 为空），导航/关闭类请求丢弃。
    fn native_callbacks(
        &self,
        session: Option<flick_domain::SurfaceSessionId>,
    ) -> NativeSurfaceHost {
        let host_tx = self.host_tx.clone();
        // 内嵌形态的位置/尺寸都写进 `AppState`：位置把卡片放到插件要求的左上角
        // （拖动偏移仍单独累加），尺寸由 `desired_size_within` 读取；任一变化都触发重排。
        // 插件可能在自身 `render`/`create` 内请求几何，此时面板实体正被借用，
        // 直接 `update` 会 panic，因此推迟到本轮 effect。
        let resize_weak = self.weak_self.clone();
        let resize: Rc<ResizeFn> = Rc::new(move |cx, position, size| {
            let weak = resize_weak.clone();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.app_state.set_surface_geometry(position, size) {
                        cx.notify();
                    }
                });
            });
        });
        // 占位文字落到输入控件（独立实体）上，捕获它的句柄；
        // defer 回调里经 `with_window(input.entity_id())` 找窗口。
        let input_entity = self.input.clone();
        let input_entity_text = self.input.clone();
        // 底栏三格写回面板视图自己的 `footer`：插件可能在 `render` 内调用，
        // 同样推迟到本轮 effect 再改状态并重绘。未声明 `footer` 的 Surface
        // 收不到任何一格（写入直接丢弃，和 `flick-plugin-protocol` 的契约一致）。
        let footer_enabled = self
            .app_state
            .panel
            .opened_surface()
            .is_some_and(|open| open.footer);
        // 三格回调统一由 `view::footer_host` 提供：写回、重绘、以及「未声明
        // `footer` 就丢弃」的短路都在那里，面板与独立窗口共用同一份实现。
        let weak = self.weak_self.clone();
        let (set_status, set_message, set_hint) = crate::view::footer_host::FooterSlots::new(
            footer_enabled,
            move |cx, pick, value| {
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        *pick(&mut this.footer) = value;
                        cx.notify();
                    });
                });
            },
        )
        .into_fns();
        NativeSurfaceHost {
            close: {
                let tx = host_tx.clone();
                Rc::new(move |_cx| {
                    if let Some(session_id) = session {
                        let _ = tx.send(flick_domain::UiToHost::SurfaceClosed { session_id });
                    }
                })
            },
            navigate: {
                let tx = host_tx.clone();
                Rc::new(move |_cx, plugin_id, surface_id, params| {
                    if let Some(from_session_id) = session {
                        let _ = tx.send(flick_domain::UiToHost::SurfaceNavigate {
                            from_session_id,
                            plugin_id: plugin_id.to_string(),
                            surface_id: surface_id.to_string(),
                            params,
                        });
                    }
                })
            },
            back: {
                let tx = host_tx.clone();
                Rc::new(move |_cx| {
                    if let Some(from_session_id) = session {
                        let _ = tx.send(flick_domain::UiToHost::SurfaceBack { from_session_id });
                    }
                })
            },
            resize,
            notice: {
                let tx = host_tx.clone();
                Rc::new(move |cx, message| {
                    // 插件可能在 `render` 内弹提示，此时面板实体与窗口都在借用中；
                    // 推迟到本轮 effect 再投递，避免重入。
                    let tx = tx.clone();
                    let message = message.to_string();
                    cx.defer(move |_cx| {
                        let _ = tx.send(flick_domain::UiToHost::Notice { message });
                    });
                })
            },
            set_search_placeholder: Rc::new(move |cx, placeholder| {
                // 与 notice 同理：插件可能在 `render` 内调用，推迟到本轮 effect 再写
                // 输入控件，避免在借用面板实体时重入。输入控件是独立实体，其
                // `EntityId` 唯一对应面板窗口，经 `with_window` 拿到 `&mut Window`。
                let input = input_entity.clone();
                let placeholder = placeholder.to_string();
                cx.defer(move |cx| {
                    cx.with_window(input.entity_id(), |window, cx| {
                        input.update(cx, |state, cx| {
                            state.set_placeholder(placeholder, window, cx);
                        });
                    });
                });
            }),
            set_search_text: {
                let input = input_entity_text;
                Rc::new(move |cx, text| {
                    let input = input.clone();
                    let text = text.to_string();
                    // 置 `emit_events = false`，这条程序化写入不会再回调插件，
                    // 否则插件与搜索框会互相驱动。
                    cx.defer(move |cx| {
                        cx.with_window(input.entity_id(), |window, cx| {
                            input.update(cx, |state, cx| state.set_value(text, window, cx));
                        });
                    });
                })
            },
            set_status,
            set_message,
            set_hint,
        }
    }

    /// 执行插件这一帧排下的宿主调用。
    ///
    /// 调用方是渲染末尾，此时面板实体不再被借用。每条都落到 `NativeSurfaceHost`
    /// 的一个回调上：关闭 / 导航 / 返回投给宿主线程，几何写回 `AppState`，底栏三格
    /// 写回本视图，提示弹桌面通知。
    fn flush_native_calls(&mut self, cx: &mut Context<Self>) {
        let Some(dispatch) = self.native_host.clone() else {
            return;
        };
        let calls = dispatch.take();
        if calls.is_empty() {
            return;
        }
        let callbacks = dispatch.callbacks().clone();
        let mut picker = crate::view::deferred_host::SlotPicker::default();
        for call in calls {
            use crate::view::deferred_host::DeferredCall;
            match call {
                DeferredCall::Close => (callbacks.close)(cx),
                DeferredCall::Back => (callbacks.back)(cx),
                DeferredCall::Navigate {
                    plugin_id,
                    surface_id,
                    params,
                } => (callbacks.navigate)(cx, &plugin_id, &surface_id, params),
                DeferredCall::Resize { position, size } => (callbacks.resize)(cx, position, size),
                DeferredCall::Notice(text) => (callbacks.notice)(cx, &text),
                DeferredCall::OpenUrl(url) => (callbacks.notice)(cx, &url),
                DeferredCall::DesktopNotify { title, body } => {
                    (callbacks.notice)(cx, &format!("{title}：{body}"));
                }
                DeferredCall::Footer { slot, value } => picker.push(slot, value),
            }
        }
        // 底栏三格可能被写多次（插件逐字段更新），只把最后一次的结果落下去。
        for (slot, value) in picker.finish() {
            match slot {
                crate::view::deferred_host::FooterSlotKind::Status => {
                    (callbacks.set_status)(cx, value);
                }
                crate::view::deferred_host::FooterSlotKind::Message => {
                    (callbacks.set_message)(cx, value);
                }
                crate::view::deferred_host::FooterSlotKind::Hint => {
                    (callbacks.set_hint)(cx, value);
                }
            }
        }
    }

    /// 搜索框向当前原生 Surface 投递一条事件。
    ///
    /// 只在 Surface 注册了 `search` 回调时投递；返回 `true` 表示插件已接管
    /// 这次输入，调用方应当据此跳过后面的动作搜索 / 提交。
    pub(crate) fn dispatch_native_search(
        &mut self,
        event: SurfaceSearchEvent<'_>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, native)) = self.native.as_ref() else {
            return false;
        };
        let Some(handler) = native.search.as_ref() else {
            return false;
        };
        handler(cx, event);
        if let SurfaceSearchEvent::Changed { text } | SurfaceSearchEvent::Submitted { text } = event
        {
            self.native_search = text.to_string();
        }
        self.native_search_handler = true;
        true
    }

    /// 把面板当前查询同步给原生 Surface。
    ///
    /// 只在文本真正变化时补投一条 `Changed`；输入框自身的回调已经投递过的
    /// 变化不会重复投递（`dispatch_native_search` 会记下已推送的文本）。
    fn sync_native_search(&mut self, cx: &mut Context<Self>) {
        let query = self.app_state.panel.query.clone();
        if !self.app_state.panel.surface_search() {
            self.native_search = query;
            return;
        }
        if self.native_search == query {
            return;
        }
        self.dispatch_native_search(SurfaceSearchEvent::Changed { text: &query }, cx);
    }
}
