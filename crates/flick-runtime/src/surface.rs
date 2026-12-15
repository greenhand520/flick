//! Surface 打开与会话管理 —— runtime 的界面侧。
//!
//! 一个 Surface 的打开要做的事：解析原生 Surface 元数据（标题、搜索框、
//! 几何、底栏）、回填插件图标与标题参数、创建会话并记录来源、关闭时回收。
//!
//! 与动作调用（[`crate::actions`]）完全独立：两边不互相引用，只通过
//! [`crate::ActionRuntime`] 契合——动作返回
//! [`flick_domain::ActionOutcome::OpenSurface`] 时由 runtime 转到这里打开。

use flick_domain::NativeSurfaceMeta;
use flick_plugin::SurfaceSession;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 一个活动 Surface 会话的运行时状态。
struct SurfaceSessionState {
    session: SurfaceSession,
}

/// 打开 Surface 前从插件清单解析出的宿主侧信息。
///
/// 由 [`crate::ActionRuntime`] 从注册表读出后传入，让本模块不必
/// 依赖注册表（两侧独立）。
pub(crate) struct SurfaceManifestInfo {
    /// 注册时声明的插件图标（内联 SVG 或路径）。
    pub(crate) plugin_icon: Option<String>,
    /// 谁画这扇窗：进程内插件由宿主建视图，进程外插件在自己的进程里开窗。
    pub(crate) rendered_by_plugin: bool,
}

/// Surface 打开引擎：持有活动会话表与原生 Surface 元数据快照。
pub(crate) struct SurfaceManager {
    /// 活动 Surface 会话映射（会话 id → 状态）。
    sessions: Arc<RwLock<HashMap<flick_domain::SurfaceSessionId, SurfaceSessionState>>>,
    /// 原生 Surface 元数据快照；由注册方注入，供目录快照重建使用。
    native_surface_meta: Arc<std::sync::RwLock<HashMap<(String, String), NativeSurfaceMeta>>>,
}

impl SurfaceManager {
    /// 创建一个空的 Surface 管理器。
    pub(crate) fn new() -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            native_surface_meta: Arc::new(std::sync::RwLock::new(HashMap::new())),
        }
    }

    /// 保存宿主侧的原生 Surface 元数据快照。
    ///
    /// 声明式 UI 删除后，Surface 展示信息由原生注册表提供；这里只保存快照，
    /// 目录刷新由 [`crate::ActionRuntime::refresh_plugins_snapshot`] 触发。
    pub(crate) fn set_native_surface_metadata(
        &self,
        entries: Vec<(String, String, NativeSurfaceMeta)>,
    ) {
        let mut guard = self
            .native_surface_meta
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clear();
        for (plugin_id, surface_id, meta) in entries {
            guard.insert((plugin_id, surface_id), meta);
        }
    }

    /// 按 `(plugin_id, surface_id)` 读取原生 Surface 元数据。
    pub(crate) fn native_surface_meta(
        &self,
        plugin_id: &str,
        surface_id: &str,
    ) -> Option<NativeSurfaceMeta> {
        self.native_surface_meta
            .read()
            .ok()
            .and_then(|guard| {
                guard
                    .get(&(plugin_id.to_string(), surface_id.to_string()))
                    .cloned()
            })
    }

    /// 把当前原生 Surface 元数据展开成目录用的描述符列表。
    pub(crate) fn surface_descriptors(
        &self,
    ) -> Vec<(String, flick_domain::SurfaceDescriptor)> {
        self.native_surface_meta
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|((plugin_id, surface_id), meta)| {
                (
                    plugin_id.clone(),
                    flick_domain::SurfaceDescriptor {
                        id: surface_id.clone(),
                        plugin_id: plugin_id.clone(),
                        title: meta.title.clone(),
                        kind: meta.kind,
                        placement: meta.placement,
                        searches: meta.needs_search,
                        settings_surface: meta.settings_surface,
                    },
                )
            })
            .collect()
    }

    /// 从指定来源 Surface 打开另一个 Surface，并把来源写入会话与返回值。
    ///
    /// `origin` 是来源会话 id；来源已不存在时按顶层打开处理（来源字段为 `None`）。
    /// `manifest` 是宿主从插件清单解析出的展示信息（图标、渲染方）。
    pub(crate) async fn open_surface_from(
        &self,
        origin: Option<flick_domain::SurfaceSessionId>,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
        manifest: SurfaceManifestInfo,
    ) -> Result<flick_domain::SurfaceOpen, String> {
        let (from_plugin_id, from_surface_id) = match origin {
            Some(origin_session) => {
                let sessions = self.sessions.read().await;
                match sessions.get(&origin_session) {
                    Some(state) => (
                        Some(state.session.plugin_id.clone()),
                        Some(state.session.surface_id.clone()),
                    ),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        let plugin_id = plugin_id.to_string();
        // search 标记来自宿主注册的原生 Surface 元数据。
        let meta = self.native_surface_meta(&plugin_id, surface_id);
        let needs_search = meta.as_ref().map(|m| m.needs_search).unwrap_or(false);
        let search_placeholder = meta
            .as_ref()
            .and_then(|m| m.search_placeholder.clone());
        // 窗口几何由插件在注册原生 Surface 时声明，随元数据一路带到外壳。
        let geometry = meta.as_ref().and_then(|m| m.geometry);
        // 是否带底栏同样在注册时声明，运行期不可切换。
        let footer = meta.as_ref().is_some_and(|m| m.footer);
        let surface_title = meta.and_then(|m| Option::from(m.title.clone()));
        let session_id = flick_domain::SurfaceSessionId::new();
        let mut effective_params = params.clone();
        if let Some(title) = surface_title {
            effective_params.insert(flick_domain::SURFACE_TITLE_PARAM.to_string(), title);
        }
        if let Some(icon) = manifest.plugin_icon {
            effective_params.insert(flick_domain::PLUGIN_ICON_PARAM.to_string(), icon);
        }
        let session = SurfaceSession {
            id: session_id,
            plugin_id: plugin_id.clone(),
            surface_id: surface_id.to_string(),
            params: effective_params.clone(),
            from_plugin_id: from_plugin_id.clone(),
            from_surface_id: from_surface_id.clone(),
        };
        self.sessions
            .write()
            .await
            .insert(session_id, SurfaceSessionState { session });
        Ok(flick_domain::SurfaceOpen {
            surface_id: surface_id.to_string(),
            session_id,
            needs_search,
            plugin_id: Some(plugin_id),
            params: effective_params,
            from_plugin_id,
            from_surface_id,
            search_placeholder,
            geometry,
            footer,
            rendered_by_plugin: manifest.rendered_by_plugin,
        })
    }

    /// 关闭一个 Surface 会话（幂等）：仅移除会话记录。
    /// 原生视图的生命周期由外壳负责（视图销毁即释放资源）。
    pub(crate) async fn surface_closed(&self, session_id: flick_domain::SurfaceSessionId) {
        let mut sessions = self.sessions.write().await;
        sessions.remove(&session_id);
    }
}

#[cfg(test)]
mod native_surface_meta_tests {
    use super::*;
    use crate::runtime::ActionRuntime;
    use flick_domain::PluginCatalog;
    use flick_plugin::ActionSpec;

    #[tokio::test]
    async fn native_surface_metadata_is_stored() {
        let runtime = ActionRuntime::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        );

        runtime.set_native_surface_metadata(vec![(
            "demo.plugin".into(),
            "demo.panel".into(),
            NativeSurfaceMeta {
                title: "Demo Panel".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                needs_search: true,
                search_placeholder: Some("输入关键词".into()),
                geometry: None,
                footer: false,
                settings_surface: false,
            },
        )]);

        let meta = runtime
            .native_surface_meta("demo.plugin", "demo.panel")
            .expect("metadata should be stored");
        assert_eq!(meta.title, "Demo Panel");
        assert!(meta.needs_search);
    }

    #[tokio::test]
    async fn settings_surface_flag_reaches_snapshot_descriptor() {
        struct NoopHandler;

        #[async_trait::async_trait]
        impl flick_plugin::ActionHandler for NoopHandler {
            async fn invoke(
                &self,
                _request: flick_domain::ActionRequest,
                _ctx: flick_domain::PluginContext,
            ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
                Ok(flick_domain::ActionOutcome::Notice {
                    message: "noop".into(),
                })
            }
        }

        struct DemoPlugin;

        impl flick_plugin::Plugin for DemoPlugin {
            fn manifest(&self) -> flick_domain::PluginManifest {
                flick_domain::PluginManifest {
                    name: "Demo".into(),
                    author: "test".into(),
                    ..flick_domain::PluginManifest::minimal("demo.plugin")
                }
            }

            fn actions(&self) -> Vec<ActionSpec> {
                vec![ActionSpec {
                    remote: false,
                    descriptor: flick_domain::ActionDescriptor::new(
                        flick_domain::ActionId::from_static("demo.plugin.run"),
                        "Run",
                        vec!["run".into()],
                        flick_domain::ConcurrencyPolicy::Parallel,
                    ),
                    handler: Arc::new(NoopHandler),
                }]
            }
        }

        let runtime = ActionRuntime::new(
            Arc::new(flick_domain::HostInfo::default()),
            Arc::new(flick_domain::NoopPaths),
        );
        runtime
            .register_plugin(&DemoPlugin)
            .await
            .expect("plugin registers");

        runtime.set_native_surface_metadata(vec![(
            "demo.plugin".into(),
            "demo.settings".into(),
            NativeSurfaceMeta {
                title: "设置".into(),
                kind: flick_domain::SurfaceKind::Panel,
                placement: flick_domain::SurfacePlacement::BelowSearchBox,
                needs_search: false,
                search_placeholder: None,
                geometry: None,
                footer: false,
                settings_surface: true,
            },
        )]);

        let descriptor = runtime
            .plugins_snapshot()
            .contributions("demo.plugin")
            .expect("plugin indexed")
            .surfaces
            .iter()
            .find(|surface| surface.id == "demo.settings")
            .expect("settings surface indexed")
            .clone();
        assert!(descriptor.settings_surface);
    }
}
