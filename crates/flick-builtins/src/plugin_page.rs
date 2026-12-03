//! 内置「插件页」插件（Phase 4）。
//!
//! 搜索命中某个插件时，宿主会给出两行结果：一行打开插件总览，一行浏览该
//! 插件的动作。两行都通过普通 Action 实现，动作把插件 id 作为纯文本输入，
//! 返回 `ActionOutcome::OpenSurface` 打开 `flick.plugin.page`。
//!
//! 贡献清单来自 [`PluginContext::catalog`]：那是宿主为**单个插件**准备的
//! 快照，插件无法借此枚举其它插件（硬约束 C3）。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, Category,
    ConcurrencyPolicy, InputType, PLUGIN_PAGE_BROWSE_ACTION_ID, PLUGIN_PAGE_OPEN_ACTION_ID,
    PLUGIN_PAGE_SURFACE_ID, PluginContext, PluginContributions, PluginKind, PluginManifest,
    PluginProfile, SurfaceContent, SurfaceEventKind, SurfaceKind, SurfacePlacement,
    UiSurfaceDecl,
};
use flick_runtime::{
    ActionHandler, ActionSpec, Plugin, SurfaceError, SurfaceHandler, SurfaceSession,
};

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

/// 把一个列表建成 `SurfaceNode::List`，空列表时给出灰色提示行。
fn list_node(id: &str, empty_hint: &str, items: Vec<(String, Option<String>)>) -> flick_domain::SurfaceNode {
    if items.is_empty() {
        return flick_domain::SurfaceNode::Text {
            id: Some(format!("{id}-empty")),
            text: empty_hint.to_string(),
            muted: true,
        };
    }
    flick_domain::SurfaceNode::List {
        id: Some(id.to_string()),
        items: items
            .into_iter()
            .map(|(title, subtitle)| flick_domain::ListItem {
                id: None,
                title,
                subtitle,
                value: None,
                badge: None,
            })
            .collect(),
    }
}

/// 渲染插件总览（含动作 / Provider / Surface 三类贡献）。
fn overview_content(contrib: &PluginContributions) -> SurfaceContent {
    let actions = contrib
        .actions
        .iter()
        .map(|item| {
            (
                item.title.clone(),
                Some(if item.description.is_empty() {
                    item.id.as_str().to_string()
                } else {
                    item.description.clone()
                }),
            )
        })
        .collect();
    let providers = contrib
        .providers
        .iter()
        .map(|item| {
            (
                item.title.clone(),
                Some(match &item.trigger {
                    Some(trigger) => format!("触发词：{trigger}"),
                    None => "参与全部查询".to_string(),
                }),
            )
        })
        .collect();
    let surfaces = contrib
        .surfaces
        .iter()
        .map(|item| (item.title.clone(), Some(item.id.clone())))
        .collect();

    SurfaceContent {
        schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
        title: Some(format!("{PAGE_TITLE} · {}", contrib.name)),
        body: vec![
            flick_domain::SurfaceNode::Heading {
                id: None,
                text: contrib.name.clone(),
            },
            flick_domain::SurfaceNode::KeyValue {
                id: None,
                key: "插件 id".into(),
                value: contrib.plugin_id.clone(),
            },
            flick_domain::SurfaceNode::KeyValue {
                id: None,
                key: "作者".into(),
                value: contrib.author.clone(),
            },
            flick_domain::SurfaceNode::KeyValue {
                id: None,
                key: "版本".into(),
                value: contrib.version.clone(),
            },
            flick_domain::SurfaceNode::Section {
                id: Some("actions".into()),
                title: Some(format!("动作（{}）", contrib.actions.len())),
                children: vec![list_node("actions-list", "该插件没有动作", actions)],
            },
            flick_domain::SurfaceNode::Section {
                id: Some("providers".into()),
                title: Some(format!("搜索 Provider（{}）", contrib.providers.len())),
                children: vec![list_node("providers-list", "该插件没有搜索 Provider", providers)],
            },
            flick_domain::SurfaceNode::Section {
                id: Some("surfaces".into()),
                title: Some(format!("Surface（{}）", contrib.surfaces.len())),
                children: vec![list_node("surfaces-list", "该插件没有 Surface", surfaces)],
            },
        ],
    }
}

/// 渲染「只看该插件动作」的浏览视图。
fn browse_content(contrib: &PluginContributions) -> SurfaceContent {
    let actions = contrib
        .actions
        .iter()
        .map(|item| (item.title.clone(), Some(item.id.as_str().to_string())))
        .collect();
    SurfaceContent {
        schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
        title: Some(format!("{PAGE_TITLE} · {} 的动作", contrib.name)),
        body: vec![
            flick_domain::SurfaceNode::Heading {
                id: None,
                text: format!("{} 的动作", contrib.name),
            },
            flick_domain::SurfaceNode::Section {
                id: Some("actions".into()),
                title: None,
                children: vec![list_node("browse-list", "该插件没有动作", actions)],
            },
        ],
    }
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
        // `mode=browse` 让 Surface 处理器渲染「仅动作」视图。
        params.insert("mode".to_string(), "browse".to_string());
        Ok(ActionOutcome::open_surface_with_params(
            PLUGIN_PAGE_SURFACE_ID,
            params,
        ))
    }
}

/// 插件页 Surface 的交互处理器。
///
/// v1 的插件页是静态只读内容，没有可交互节点；收到事件时回显同样的
/// 只读提示，避免 UI 因错误而中断会话。
pub struct PluginPageSurfaceHandler;

#[async_trait::async_trait]
impl SurfaceHandler for PluginPageSurfaceHandler {
    async fn on_event(
        &self,
        session: &SurfaceSession,
        event: SurfaceEventKind,
        ctx: PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        let plugin_id = session.param("plugin_id").unwrap_or_default().to_string();
        let catalog = ctx.catalog().ok_or(SurfaceError {
            message: "插件目录不可用".into(),
        })?;
        let contrib = catalog.contributions(&plugin_id).ok_or(SurfaceError {
            message: format!("未找到插件：{plugin_id}"),
        })?;
        // 页内搜索（Scoped Search）：按标题过滤该插件的动作列表。
        match event {
            SurfaceEventKind::SearchChanged { text } => {
                let query = text.trim().to_lowercase();
                let actions: Vec<(String, Option<String>)> = contrib
                    .actions
                    .iter()
                    .filter(|item| {
                        query.is_empty()
                            || item.title.to_lowercase().contains(&query)
                            || item.id.as_str().to_lowercase().contains(&query)
                    })
                    .map(|item| (item.title.clone(), Some(item.id.as_str().to_string())))
                    .collect();
                Ok(SurfaceContent {
                    schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
                    title: Some(format!("{PAGE_TITLE} · {}", contrib.name)),
                    body: vec![flick_domain::SurfaceNode::Section {
                        id: Some("actions".into()),
                        title: Some(format!("动作（{}）", contrib.actions.len())),
                        children: vec![list_node("browse-list", "没有匹配的动作", actions)],
                    }],
                })
            }
            _ => Ok(overview_content(&contrib)),
        }
    }

    async fn render(
        &self,
        session: &SurfaceSession,
        params: &std::collections::BTreeMap<String, String>,
        ctx: PluginContext,
    ) -> Result<SurfaceContent, SurfaceError> {
        let plugin_id = params
            .get("plugin_id")
            .cloned()
            .or_else(|| session.param("plugin_id").map(str::to_string))
            .ok_or(SurfaceError {
                message: "缺少插件 id".into(),
            })?;
        let catalog = ctx.catalog().ok_or(SurfaceError {
            message: "插件目录不可用".into(),
        })?;
        let contrib = catalog.contributions(&plugin_id).ok_or(SurfaceError {
            message: format!("未找到插件：{plugin_id}"),
        })?;
        match params.get("mode").map(String::as_str) {
            Some("browse") => Ok(browse_content(&contrib)),
            _ => Ok(overview_content(&contrib)),
        }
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
            surfaces: vec![UiSurfaceDecl {
                id: PLUGIN_PAGE_SURFACE_ID.into(),
                title: PAGE_TITLE.into(),
                kind: SurfaceKind::Panel,
                default_placement: SurfacePlacement::BelowSearchBox,
                needs_search: false,
                search_placeholder: None,
            }],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
        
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

    fn surface_handler(&self) -> Option<Arc<dyn SurfaceHandler>> {
        Some(Arc::new(PluginPageSurfaceHandler))
    }
}
