//! 内置「插件页」插件（Phase 4）。
//!
//! 搜索命中某个插件时，宿主会给出两行结果：一行打开插件总览，一行浏览该
//! 插件的动作。两行都通过普通 Action 实现，动作把插件 id 作为纯文本输入，
//! 返回 `ActionOutcome::OpenSurface` 打开 `flick.plugin.page`。
//!
//! 贡献清单来自 [`PluginContext::catalog`]：那是宿主为**单个插件**准备的
//! 快照，插件无法借此枚举其它插件（硬约束 C3）。
//!
//! 声明式 UI 删除后，插件页由宿主原生视图渲染；本插件只负责把贡献快照作为
//! 参数交给 Surface 会话，不再自己生成内容树。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, Category,
    ConcurrencyPolicy, InputType, PLUGIN_PAGE_BROWSE_ACTION_ID, PLUGIN_PAGE_OPEN_ACTION_ID,
    PLUGIN_PAGE_SURFACE_ID, PluginContext, PluginContributions, PluginKind, PluginManifest,
    PluginProfile,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};

/// 插件页 Surface 的展示标题。
const PAGE_TITLE: &str = "插件";

/// 读取输入里的插件 id。
fn requested_plugin_id(request: &ActionRequest) -> Result<String, ActionError> {
    if request.input.kind != InputType::PlainText {
        return Err(ActionError::InvalidInput {
            message: "plugin page actions only accept plain-text input".into(),
        });
    }
    let plugin_id = request.input.text.trim().to_string();
    if plugin_id.is_empty() {
        return Err(ActionError::InvalidInput {
            message: "plugin id is required".into(),
        });
    }
    Ok(plugin_id)
}

/// 取插件贡献快照；宿主未注入目录时明确报错，便于诊断。
fn contributions(ctx: &PluginContext, plugin_id: &str) -> Result<PluginContributions, ActionError> {
    let catalog = ctx.catalog().ok_or_else(|| ActionError::Unavailable {
        reason: "插件目录不可用".into(),
    })?;
    catalog
        .contributions(plugin_id)
        .ok_or_else(|| ActionError::UnknownAction {
            action_id: plugin_id.to_string(),
        })
}

/// 打开插件总览的动作。
pub struct OpenPageHandler;

#[async_trait::async_trait]
impl ActionHandler for OpenPageHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let plugin_id = requested_plugin_id(&request)?;
        let contrib = contributions(&ctx, &plugin_id)?;
        Ok(ActionOutcome::open_surface_with_params(
            PLUGIN_PAGE_SURFACE_ID,
            page_params(&contrib),
        ))
    }
}

/// 构造插件页参数：被查看插件 id + 序列化的贡献快照（供原生视图使用）。
fn page_params(contrib: &flick_domain::catalog::PluginContributions) -> std::collections::BTreeMap<String, String> {
    let mut params = std::collections::BTreeMap::new();
    params.insert("plugin_id".to_string(), contrib.plugin_id.clone());
    if let Ok(json) = serde_json::to_string(contrib) {
        params.insert("contributions".to_string(), json);
    }
    params
}

/// 浏览插件动作的动作。
pub struct BrowsePageHandler;

#[async_trait::async_trait]
impl ActionHandler for BrowsePageHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let plugin_id = requested_plugin_id(&request)?;
        let contrib = contributions(&ctx, &plugin_id)?;
        let mut params = page_params(&contrib);
        // `mode=browse` 让原生视图展示「仅动作」视图。
        params.insert("mode".to_string(), "browse".to_string());
        Ok(ActionOutcome::open_surface_with_params(
            PLUGIN_PAGE_SURFACE_ID,
            params,
        ))
    }
}

/// 构造打开插件页的动作描述符。
pub fn open_descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(PLUGIN_PAGE_OPEN_ACTION_ID),
        "插件信息",
        vec!["plugin".into(), "插件".into(), "插件页".into()],
        ConcurrencyPolicy::Parallel,
    )
}

/// 构造浏览插件动作的描述符。
pub fn browse_descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(PLUGIN_PAGE_BROWSE_ACTION_ID),
        "浏览插件动作",
        vec!["plugin actions".into(), "插件动作".into()],
        ConcurrencyPolicy::Parallel,
    )
}

/// 内置插件页插件。
pub struct PluginPagePlugin;

impl Plugin for PluginPagePlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.builtin.plugin_page".into(),
            name: PAGE_TITLE.into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["plugin".into(), "插件".into(), "插件页".into()],
            profile: PluginProfile {
                description: "内置插件页：展示单个插件的动作、搜索 Provider 与 Surface。".into(),
                categories: vec![Category::System],
                tags: vec!["plugin".into(), "ui".into()],
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],

            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![
            ActionSpec {
                descriptor: open_descriptor(),
                handler: Arc::new(OpenPageHandler),
            },
            ActionSpec {
                descriptor: browse_descriptor(),
                handler: Arc::new(BrowsePageHandler),
            },
        ]
    }
}
