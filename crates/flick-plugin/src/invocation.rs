//! 统一调用模型：搜索结果、快捷键、CLI、插件互调都指向同一组类型。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::action::{ActionInput, ActionOutcome, Deadline};
use crate::id::{ActionId, InvocationId, SurfaceSessionId};
use crate::plugin::SurfacePosition;
use crate::schema::InputSchema;

/// 调用目标：全系统只有两种稳定目标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InvocationTarget {
    /// 执行一个 Action，可携带预填参数。
    Action {
        /// 目标 Action。
        action_id: ActionId,
        /// 预填的输入。
        input: ActionInput,
    },
    /// 打开插件提供的 Surface。
    ///
    /// Surface id 只在插件内部唯一，因此这里必须同时携带所属插件 id，
    /// 由宿主按 `(plugin_id, surface_id)` 精确解析，避免同名 Surface 误命中。
    Surface {
        /// 目标 Surface 所属插件 id。
        plugin_id: String,
        /// Surface id。
        surface_id: String,
        /// 打开参数（键值对，由 Surface 自行解释）。
        params: BTreeMap<String, String>,
    },
}

impl InvocationTarget {
    /// 构造一个不带输入的 Action 目标（`InputType::None`）。
    pub fn action(action_id: ActionId) -> Self {
        Self::Action {
            action_id,
            input: ActionInput::none(),
        }
    }

    /// 构造一个带预填输入的 Action 目标。
    pub fn action_with_input(action_id: ActionId, input: ActionInput) -> Self {
        Self::Action { action_id, input }
    }

    /// 构造一个不带参数的 Surface 目标。
    pub fn surface(plugin_id: impl Into<String>, surface_id: impl Into<String>) -> Self {
        Self::Surface {
            plugin_id: plugin_id.into(),
            surface_id: surface_id.into(),
            params: BTreeMap::new(),
        }
    }

    /// 构造带打开参数的 Surface 目标。
    pub fn surface_with_params(
        plugin_id: impl Into<String>,
        surface_id: impl Into<String>,
        params: BTreeMap<String, String>,
    ) -> Self {
        Self::Surface {
            plugin_id: plugin_id.into(),
            surface_id: surface_id.into(),
            params,
        }
    }

    /// 若目标是 Action，返回其 id。
    pub fn action_id(&self) -> Option<&ActionId> {
        match self {
            Self::Action { action_id, .. } => Some(action_id),
            Self::Surface { .. } => None,
        }
    }

    /// 若目标是 Surface，返回其 id。
    pub fn surface_id(&self) -> Option<&str> {
        match self {
            Self::Action { .. } => None,
            Self::Surface { surface_id, .. } => Some(surface_id.as_str()),
        }
    }

    /// 若目标是 Surface，返回其所属插件 id。
    pub fn surface_plugin_id(&self) -> Option<&str> {
        match self {
            Self::Action { .. } => None,
            Self::Surface { plugin_id, .. } => Some(plugin_id.as_str()),
        }
    }
}

/// 一次调用的来源；宿主据此决定权限与 `NeedsInput` 的处理方式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InvocationSource {
    /// 搜索面板点击/回车。
    Search,
    /// 全局快捷键。
    Hotkey,
    /// 命令行。
    Cli,
    /// 宿主内部（启动流程、托盘等）。
    Internal,
    /// 其他插件调用 Capability。
    Plugin {
        /// 调用方插件 id。
        plugin_id: String,
    },
    /// 系统事件（剪贴板、文件监视器、定时器等）。
    SystemEvent,
    /// MCP 接口（外部智能体入口）。
    Mcp,
}

/// 一次调用的完整请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InvocationRequest {
    /// 本次调用 id，用于回执与取消。
    pub invocation_id: InvocationId,
    /// 调用目标。
    pub target: InvocationTarget,
    /// 调用来源；同时承载调用方身份（插件场景带 `plugin_id`）。
    pub source: InvocationSource,
    /// 超时预算。
    pub deadline: Deadline,
}

/// 缺参数时给面板的提示信息（决定左侧标题与占位符；图标由宿主按插件注册信息渲染）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPromptUi {
    /// 作用域名称，例如 “DuckDuckGo”。
    pub label: String,
    /// 输入框占位符。
    pub placeholder: String,
}

/// 保留键：Surface 的展示标题，取自注册时声明的 `NativeSurfaceMeta::title`。
pub const SURFACE_TITLE_PARAM: &str = "__flick.surface_title";

/// 保留键：Surface 所属插件的图标（SVG 文本或路径）；插件未声明图标时缺省。
pub const PLUGIN_ICON_PARAM: &str = "__flick.plugin_icon";

/// 一次 Surface 打开的结果：新会话 id + 是否需要搜索框。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceOpen {
    /// 目标 Surface 的 id（在所属插件内唯一）。
    pub surface_id: String,
    /// 新建会话 id。
    pub session_id: SurfaceSessionId,
    /// 该 Surface 是否需要宿主搜索框。
    pub needs_search: bool,
    /// 该 Surface 所属插件 id。
    pub plugin_id: Option<String>,
    /// 打开 Surface 时携带的参数。
    ///
    /// 宿主会在其中写入 [`SURFACE_TITLE_PARAM`] 等保留键，插件自带的键不要以
    /// `"__flick."` 开头。
    pub params: BTreeMap<String, String>,
    /// 来源 Surface 所属插件 id；仅当本 Surface 由另一个 Surface 内导航打开时存在。
    #[serde(default)]
    pub from_plugin_id: Option<String>,
    /// 来源 Surface id（在来源插件内唯一）；顶层打开时为 `None`。
    #[serde(default)]
    pub from_surface_id: Option<String>,
    /// 该 Surface 搜索框的占位提示；`None` 时宿主回退为 `"搜索"`。
    #[serde(default)]
    pub search_placeholder: Option<String>,
    /// 插件请求的窗口尺寸与位置；`None` 时宿主使用默认布局。
    #[serde(default)]
    pub geometry: Option<SurfacePosition>,
    /// 该 Surface 是否在面板底部显示三格底栏。
    ///
    /// 由插件在注册原生 Surface 时声明（`NativeSurfaceMeta::footer`），
    /// 创建 Surface 前确定，运行期不可切换。
    #[serde(default)]
    pub footer: bool,
    /// 这个 Surface 的窗口是不是由**插件进程**自己开、自己画。
    ///
    /// 由所属插件的 [`crate::PluginKind`] 决定（见
    /// [`crate::PluginKind::renders_in_plugin_process`]），在创建 Surface
    /// 之前就确定：宿主据此决定「自己建视图」还是「把 `OpenWindow` 投给
    /// 插件进程」。
    #[serde(default)]
    pub rendered_by_plugin: bool,
}

/// 一次动作调用的结果：普通完成，或打开了一个 Surface。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InvokeOutcome {
    /// 动作正常完成（Text / Notice / Error / NeedsInput 等，但不含 OpenSurface）。
    Completed(ActionOutcome),
    /// 动作请求打开 Surface，运行时已完成渲染与会话创建。
    SurfaceOpened(SurfaceOpen),
}

/// 调用结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InvocationResult {
    /// Action 执行完成。
    Completed(ActionOutcome),
    /// Surface 已打开（附带首帧内容，UI 可直接渲染）。
    SurfaceOpened(SurfaceOpen),
    /// 目标不存在或不可用（动态结果失效、插件被禁用等）。
    TargetNotFound {
        /// 原始目标，便于调用方记录。
        target: InvocationTarget,
    },
    /// 缺少必填参数，需要用户输入。
    NeedsInput {
        /// 补齐参数后应提交的目标模板。
        submit: InvocationTarget,
        /// 参数声明。
        schema: InputSchema,
        /// 预填到输入框的文本。
        prefill: String,
        /// 面板提示信息。
        ui: InputPromptUi,
    },
    /// 请求本身非法（参数不合法、来源不允许等）。
    Invalid {
        /// 人类可读的原因。
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_open_carries_origin_surface() {
        let open = SurfaceOpen {
            surface_id: "detail".to_string(),
            session_id: SurfaceSessionId::new(),
            needs_search: false,
            plugin_id: Some("demo.plugin".to_string()),
            params: BTreeMap::new(),
            from_plugin_id: Some("demo.plugin".to_string()),
            from_surface_id: Some("info".to_string()),
            search_placeholder: None,
            rendered_by_plugin: false,
            geometry: None,
            footer: false,
        };
        let json = serde_json::to_string(&open).expect("serialize");
        let back: SurfaceOpen = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.from_plugin_id.as_deref(), Some("demo.plugin"));
        assert_eq!(back.from_surface_id.as_deref(), Some("info"));
    }

    /// `footer` 是后加字段：旧 daemon / 旧插件不带它时必须解析为 `false`。
    #[test]
    fn surface_open_footer_defaults_to_false() {
        let json = r#"{
            "surface_id": "page",
            "session_id": "00000000-0000-0000-0000-000000000001",
            "needs_search": true,
            "plugin_id": null,
            "params": {}
        }"#;
        let open: SurfaceOpen = serde_json::from_str(json).unwrap();
        assert!(!open.footer);
        let round = serde_json::to_string(&open).unwrap();
        assert!(round.contains("\"footer\":false"), "{round}");
    }

    #[test]
    fn action_target_carries_id_and_input() {
        let target = InvocationTarget::action_with_input(
            ActionId::from_static("flick.builtin.apps.launch"),
            ActionInput::plain_text("firefox"),
        );
        assert_eq!(
            target.action_id().map(|id| id.as_str()),
            Some("flick.builtin.apps.launch")
        );
        assert!(target.surface_id().is_none());
    }

    #[test]
    fn surface_target_carries_params() {
        let mut target =
            InvocationTarget::surface("flick.builtin.apps", "flick.builtin.apps.library");
        if let InvocationTarget::Surface { params, .. } = &mut target {
            params.insert("group".to_string(), "dev".to_string());
        }
        assert_eq!(target.surface_id(), Some("flick.builtin.apps.library"));
        assert!(target.action_id().is_none());
    }

    #[test]
    fn invocation_request_roundtrips_through_json() {
        let request = InvocationRequest {
            invocation_id: InvocationId::new(),
            target: InvocationTarget::action(ActionId::from_static("flick.builtin.echo.v1.echo")),
            source: InvocationSource::Cli,
            deadline: Deadline::from_secs(5),
        };
        let json = serde_json::to_string(&request).expect("序列化");
        let back: InvocationRequest = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, request);
    }

    #[test]
    fn needs_input_result_roundtrips_through_json() {
        let result = InvocationResult::NeedsInput {
            submit: InvocationTarget::action_with_input(
                ActionId::from_static("flick.builtin.web-search.search"),
                ActionInput::plain_text(""),
            ),
            schema: InputSchema::empty(),
            prefill: "rust".to_string(),
            ui: InputPromptUi {
                label: "DuckDuckGo".to_string(),
                placeholder: "用 DuckDuckGo 搜索…".to_string(),
            },
        };
        let json = serde_json::to_string(&result).expect("序列化");
        let back: InvocationResult = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, result);
    }

    #[test]
    fn plugin_source_records_plugin_id() {
        let source = InvocationSource::Plugin {
            plugin_id: "flick.builtin.ocr".to_string(),
        };
        assert_eq!(
            serde_json::to_string(&source).expect("序列化"),
            "{\"Plugin\":{\"plugin_id\":\"flick.builtin.ocr\"}}"
        );
    }
}
