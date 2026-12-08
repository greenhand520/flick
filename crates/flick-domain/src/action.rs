//! 核心动作类型：描述符、请求、输入、结果。

use crate::error::ActionError;
use crate::execution::ActionSource;
use crate::id::{ActionId, InvocationId};
use crate::paths::PluginPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

// ─── 动作关键词 ──────────────────────────────────────────────────────────

/// 每个动作容许的最少关键词数。
pub const KEYWORDS_MIN: usize = 1;
/// 每个动作容许的最多关键词数（对齐 uTools 功能指令，最多 5 个）。
pub const KEYWORDS_MAX: usize = 5;

/// 关键词规范化/校验错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeywordError {
    /// 少于下限。
    TooFew(usize),
    /// 多于上限。
    TooMany(usize),
}

impl std::fmt::Display for KeywordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeywordError::TooFew(n) => {
                write!(f, "关键词至少 {KEYWORDS_MIN} 个，当前 {n} 个")
            }
            KeywordError::TooMany(n) => {
                write!(f, "关键词最多 {KEYWORDS_MAX} 个，当前 {n} 个")
            }
        }
    }
}

impl std::error::Error for KeywordError {}

/// 规范化关键词列表：去首尾空白、丢弃空串、去重（保留首次出现），
/// 再校验个数落在 [`KEYWORDS_MIN`, `KEYWORDS_MAX`]。
pub fn normalize_keywords(raw: &[String]) -> Result<Vec<String>, KeywordError> {
    let mut out: Vec<String> = Vec::new();
    for kw in raw {
        let t = kw.trim();
        if t.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| existing == t) {
            out.push(t.to_string());
        }
    }
    if out.len() < KEYWORDS_MIN {
        return Err(KeywordError::TooFew(out.len()));
    }
    if out.len() > KEYWORDS_MAX {
        return Err(KeywordError::TooMany(out.len()));
    }
    Ok(out)
}

// ─── 描述符 ───────────────────────────────────────────────────────────────

/// 描述已注册的动作，用于路由和展示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionDescriptor {
    pub id: ActionId,
    /// 动作版本号，默认 `1.0.0`。
    pub version: String,
    pub title: String,
    /// 用于纯文本搜索召回的关键词。
    pub keywords: Vec<String>,
    pub concurrency: ConcurrencyPolicy,
    /// 该动作是否可作为搜索阶段被调用，返回 `ActionOutcome::Data` 归一化为执行项。
    pub search_invocable: bool,
    /// 该动作接受的输入入口；空列表表示不接受任何输入。
    #[serde(default)]
    pub input_matchers: Vec<InputMatcher>,
    pub visibility: ActionVisibility,
    /// 动作额外声明的权限；实际生效权限 = 插件权限 ∪ 动作权限。
    #[serde(default)]
    pub permissions: Vec<String>,
}

impl ActionDescriptor {
    pub fn new(
        id: ActionId,
        title: impl Into<String>,
        keywords: Vec<String>,
        concurrency: ConcurrencyPolicy,
    ) -> Self {
        Self {
            id,
            version: "1.0.0".into(),
            title: title.into(),
            keywords,
            concurrency,
            search_invocable: false,
            input_matchers: Vec::new(),
            visibility: ActionVisibility::Public,
            permissions: Vec::new(),
        }
    }

    /// 计算动作实际拥有的权限：插件声明的权限自动继承，再与动作自身权限合并去重。
    pub fn effective_permissions(&self, plugin_permissions: &[String]) -> Vec<String> {
        let mut result = Vec::new();
        for permission in plugin_permissions.iter().chain(self.permissions.iter()) {
            if !result.iter().any(|existing| existing == permission) {
                result.push(permission.clone());
            }
        }
        result
    }
}

/// 动作的并发策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConcurrencyPolicy {
    /// 多次调用可以并行运行。
    Parallel,
    /// 同一时间只允许一次调用；新请求将排队或被拒绝。
    Exclusive,
}

// ─── 输入 ────────────────────────────────────────────────────────────────────

/// 动作调用的输入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionInput {
    pub kind: InputType,
    pub text: String,
    /// 仅当 `kind == ClipboardImage` 时携带；图片字节来自剪贴板，不要求是磁盘文件。
    #[serde(default)]
    pub image: Option<ImageData>,
    /// 多文件/文件夹输入；`text` 仍保留首个 file:// URI。
    #[serde(default)]
    pub files: Vec<FileInput>,
    /// 按动作 `input_schema` 声明传入的字段值（如 CLI 的 `--param key=value`）。
    ///
    /// 与 `text` 并行：`text` 是搜索框的原始输入，这里放结构化参数。
    /// 未声明 schema 的动作可以忽略它。
    #[serde(default)]
    pub fields: std::collections::BTreeMap<String, String>,
}

impl ActionInput {
    pub fn plain_text(text: impl Into<String>) -> Self {
        Self {
            kind: InputType::PlainText,
            text: text.into(),
            image: None,
            files: Vec::new(),
            fields: std::collections::BTreeMap::new(),
        }
    }

    /// 构造一张来自剪贴板的图片输入。图片不要求落盘为文件。
    pub fn clipboard_image(mime: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            kind: InputType::ClipboardImage,
            text: String::new(),
            image: Some(ImageData {
                mime: mime.into(),
                bytes,
            }),
            files: Vec::new(),
            fields: std::collections::BTreeMap::new(),
        }
    }

    /// 构造“无输入”的归一化输入（供 `InputType::None` 的动作使用）。
    pub fn none() -> Self {
        Self {
            kind: InputType::None,
            text: String::new(),
            image: None,
            files: Vec::new(),
            fields: std::collections::BTreeMap::new(),
        }
    }

    /// 附带按 `input_schema` 声明传入的字段值。
    pub fn with_fields(mut self, fields: std::collections::BTreeMap<String, String>) -> Self {
        self.fields = fields;
        self
    }

    /// 读取一个声明字段；未传时返回 `None`。
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }
}

/// 图片输入数据。`mime` 为 MIME 类型，`bytes` 为原始图片字节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageData {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// 多文件/文件夹输入项；`text` 仍保留首个 file:// URI。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInput {
    /// `file://` URI。
    pub uri: String,
    /// 面向用户展示的文件名。
    pub display_name: String,
    /// 小写扩展名（不带点）。
    pub extension: Option<String>,
    /// 是否为目录。
    pub is_dir: bool,
    /// 探测到的 MIME 类型。
    pub mime: Option<String>,
}

/// Phase 1 输入类型分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum InputType {
    #[default]
    PlainText,
    Url,
    PathCandidate,
    MathExpression,
    File,
    Files,
    /// 剪贴板中的临时图片（例如截图后复制），不要求对应磁盘文件。
    ClipboardImage,
    /// 没有输入类型（动作不接受输入）
    None,
}

// ─── 输入匹配指令（对齐 uTools「匹配指令」）─────────────────────────────────

/// uTools「匹配指令」的等价物。命中即召回动作；`label` 是命中时展示的入口名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputMatcher {
    /// 正则匹配特定文本。空串或「万能正则」视为永不匹配。
    Regex {
        label: String,
        #[serde(default)]
        pattern: String,
        #[serde(default)]
        min_length: Option<usize>,
        #[serde(default)]
        max_length: Option<usize>,
    },
    /// 匹配任意文本（可排除、可限长）。普通纯文本动作靠它召回。
    Over {
        label: String,
        #[serde(default)]
        exclude: Option<String>,
        #[serde(default)]
        min_length: Option<usize>,
        #[serde(default)]
        max_length: Option<usize>,
    },
    /// 匹配粘贴/拖入图像。
    Img { label: String },
    /// 匹配文件或文件夹。
    Files {
        label: String,
        #[serde(default)]
        file_type: Option<FileMatchType>,
        /// 扩展名白名单（小写、不带点）。与 `match_pattern` 最多配置一个。
        #[serde(default)]
        extensions: Vec<String>,
        /// 匹配文件名的正则（对应 uTools 的 `match` 字段）。
        #[serde(default, rename = "match")]
        match_pattern: Option<String>,
        #[serde(default)]
        min_length: Option<usize>,
        #[serde(default)]
        max_length: Option<usize>,
    },
    /// 匹配当前活动窗口。本轮仅占位，匹配恒不命中。
    Window {
        label: String,
        #[serde(default)]
        app: Vec<String>,
        #[serde(default)]
        title: Option<String>,
    },
}

/// `Files` 的文件类型限定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileMatchType {
    File,
    Directory,
}

/// 指向文件的引用（仅接受 `file://` URI）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub uri: String, // 仅接受 file://
    pub display_name: String,
    pub mime: Option<String>,
}

/// 动作对用户的可见性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ActionVisibility {
    #[default]
    Public,
    Internal,
}

// ─── 请求 ──────────────────────────────────────────────────────────────────

/// 执行已注册动作的请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRequest {
    pub invocation_id: InvocationId,
    pub action_id: ActionId,
    pub input: ActionInput,
    /// 发起该请求的阶段，默认 UI。
    #[serde(default)]
    pub source: ActionSource,
    pub deadline: Deadline,
}

impl ActionRequest {
    /// 创建 Echo 动作请求（Phase 0 便捷方法）。
    pub fn new_echo(text: &str) -> Self {
        Self {
            invocation_id: InvocationId::new(),
            action_id: ActionId::from_static("flick.builtin.echo.v1.echo"),
            input: ActionInput::plain_text(text),
            source: ActionSource::Ui,
            deadline: Deadline::from_secs(30),
        }
    }
}

// ─── 截止时间 ─────────────────────────────────────────────────────────────────

/// 调用的截止时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deadline {
    pub timeout: Duration,
}

impl Deadline {
    pub fn from_secs(secs: u64) -> Self {
        Self {
            timeout: Duration::from_secs(secs),
        }
    }
}

// ─── 上下文 ──────────────────────────────────────────────────────────────────

/// 调用期间提供给插件的运行时上下文。
///
/// 携带取消令牌、宿主信息、**调用入口固定的设置快照**，以及可选的 secret
/// 读取器（实时解密，不放进快照，避免 `Debug` 泄露明文）和插件目录提供者。
///
/// 插件动作一定拥有 `plugin_id`、`host_info` 与 `paths`：所有非 Option 成员
/// 都必须由 [`Self::new`] 显式传入，单测也需注入 `NoopPaths` / `HostInfo::default()`
/// 等 Fake；只有 `secrets` 保持可选，通过 [`Self::with_secrets`] 补充。
pub struct PluginContext {
    /// 协作式取消句柄（具体实现由宿主注入）。
    pub cancellation: std::sync::Arc<dyn crate::cancellation::Cancellation>,
    /// 启动时注入的宿主信息（由适配器采集）。
    pub host_info: Arc<crate::host::HostInfo>,
    /// 本次调用固定的设置快照（只含非 secret 值，已合并声明默认值）。
    pub settings: crate::settings::ConfigSnapshot,
    /// 当前动作所属插件 id；所有动作都必须归属某个插件。
    pub plugin_id: String,
    /// secret 值读取器；宿主未提供服务时为 `None`。
    pub secrets: Option<std::sync::Arc<dyn crate::settings::SettingSecretReader>>,
    /// 插件数据目录提供者；由 `flick-data` 实现、宿主注入。
    pub paths: Arc<dyn PluginPaths>,
    /// 插件目录快照；宿主注入后，插件页动作可读取**自身**的贡献清单。
    ///
    /// 保持可选：普通动作不需要它，测试替身也无需构造。
    pub catalog: Option<Arc<dyn crate::catalog::PluginCatalog>>,
    /// 宿主当前主题；插件首次绘制与主题切换时读取。
    theme: crate::ui::ThemeMode,
    /// 可选插件数据存储；由运行时注入。
    data: Option<std::sync::Arc<dyn crate::plugin_data::PluginDataStore>>,
    /// 能力调用器；宿主注入后插件可调用其它插件提供的能力。
    ///
    /// 只表达「调用哪个能力、传什么输入」，调用方身份由宿主绑定。
    capability_invoker: Option<std::sync::Arc<dyn crate::capability::CapabilityInvoker>>,
    /// 宿主注入的平台能力；未注入时插件应自行降级。
    platform: Option<std::sync::Arc<dyn crate::plugin_platform::PluginPlatform>>,
}

impl PluginContext {
    /// 构造上下文；所有非 Option 成员都必须显式传入。
    ///
    /// 单测可传 `Arc::new(HostInfo::default())`、`ConfigSnapshot::empty()`、
    /// `Arc::new(NoopPaths)` 等 Fake；`secrets` 用 [`Self::with_secrets`] 补充。
    pub fn new(
        cancellation: std::sync::Arc<dyn crate::cancellation::Cancellation>,
        host_info: Arc<crate::host::HostInfo>,
        settings: crate::settings::ConfigSnapshot,
        plugin_id: impl Into<String>,
        paths: Arc<dyn PluginPaths>,
    ) -> Self {
        Self {
            cancellation,
            host_info,
            settings,
            plugin_id: plugin_id.into(),
            secrets: None,
            paths,
            catalog: None,
            theme: crate::ui::ThemeMode::Dark,
            data: None,
            capability_invoker: None,
            platform: None,
        }
    }

    /// 注入插件目录快照（链式）。
    pub fn with_catalog(
        mut self,
        catalog: Option<Arc<dyn crate::catalog::PluginCatalog>>,
    ) -> Self {
        self.catalog = catalog;
        self
    }

    /// 设置宿主主题，供运行时构造上下文时链式调用。
    pub fn with_theme(mut self, theme: crate::ui::ThemeMode) -> Self {
        self.theme = theme;
        self
    }

    /// 返回宿主当前主题。
    pub fn theme(&self) -> crate::ui::ThemeMode {
        self.theme
    }

    /// 注入插件数据存储（链式）。
    pub fn with_data(
        mut self,
        data: std::sync::Arc<dyn crate::plugin_data::PluginDataStore>,
    ) -> Self {
        self.data = Some(data);
        self
    }

    /// 注入平台能力（链式）。
    ///
    /// 宿主未注入时插件拿不到入口，应由插件自行降级。
    pub fn with_platform(
        mut self,
        platform: Option<std::sync::Arc<dyn crate::plugin_platform::PluginPlatform>>,
    ) -> Self {
        self.platform = platform;
        self
    }

    /// 取得平台能力；宿主未注入时为 `None`。
    pub fn platform(&self) -> Option<&dyn crate::plugin_platform::PluginPlatform> {
        self.platform.as_deref()
    }

    /// 注入能力调用器（链式）。
    ///
    /// 运行时为每个上下文注入一个绑定到 `plugin_id` 的调用器；
    /// 宿主未注入时插件拿不到入口，应由插件自行降级。
    pub fn with_capability_invoker(
        mut self,
        invoker: Option<std::sync::Arc<dyn crate::capability::CapabilityInvoker>>,
    ) -> Self {
        self.capability_invoker = invoker;
        self
    }

    /// 取得能力调用器；宿主未注入时为 `None`。
    pub fn capability_invoker(&self) -> Option<&dyn crate::capability::CapabilityInvoker> {
        self.capability_invoker.as_deref()
    }

    /// 读取并反序列化插件私有数据；key 不存在返回 `None`。
    pub fn data_get<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, crate::plugin_data::PluginDataError> {
        crate::plugin_data::validate_key(key)?;
        let value = self
            .data_store()?
            .get(&self.plugin_id, key)?;
        value
            .map(crate::plugin_data::decode_value)
            .transpose()
    }

    /// 序列化并写入插件私有数据。
    pub fn data_set<T: serde::Serialize>(
        &self,
        key: &str,
        value: &T,
    ) -> Result<(), crate::plugin_data::PluginDataError> {
        crate::plugin_data::validate_key(key)?;
        let value = crate::plugin_data::encode_value(value)?;
        self.data_store()?.set(&self.plugin_id, key, &value)
    }

    /// 删除一个键；返回是否确实删除。
    pub fn data_delete(&self, key: &str) -> Result<bool, crate::plugin_data::PluginDataError> {
        crate::plugin_data::validate_key(key)?;
        self.data_store()?.delete(&self.plugin_id, key)
    }

    /// 按前缀列出键值；空前缀表示全部。
    pub fn data_list(
        &self,
        prefix: &str,
    ) -> Result<Vec<(String, serde_json::Value)>, crate::plugin_data::PluginDataError> {
        self.data_store()?.list(&self.plugin_id, prefix)
    }

    /// 清空当前插件的全部数据，返回删除条数。
    pub fn data_clear(&self) -> Result<usize, crate::plugin_data::PluginDataError> {
        self.data_store()?.clear(&self.plugin_id)
    }

    /// 取得数据存储；未注入时返回 `Unavailable`。
    fn data_store(
        &self,
    ) -> Result<&std::sync::Arc<dyn crate::plugin_data::PluginDataStore>, crate::plugin_data::PluginDataError>
    {
        self.data
            .as_ref()
            .ok_or(crate::plugin_data::PluginDataError::Unavailable)
    }

    /// 读取插件目录快照；宿主未注入时为 `None`。
    pub fn catalog(&self) -> Option<&dyn crate::catalog::PluginCatalog> {
        self.catalog.as_deref()
    }

    /// 设置 secret 读取器（链式）。
    pub fn with_secrets(
        mut self,
        secrets: Option<std::sync::Arc<dyn crate::settings::SettingSecretReader>>,
    ) -> Self {
        self.secrets = secrets;
        self
    }

    /// 本次调用的设置快照。
    pub fn settings(&self) -> &crate::settings::ConfigSnapshot {
        &self.settings
    }

    /// 当前动作所属插件 id。
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// 读取一个 secret 值；无读取器或不存在时返回 `None`。
    pub fn secret(&self, key: &str) -> Option<String> {
        self.secrets.as_ref()?.secret(&self.plugin_id, key)
    }

    /// 当前插件的持久数据目录；目录创建失败或 id 非法时返回 `None`。
    pub fn data_dir(&self) -> Option<PathBuf> {
        self.paths.data_dir(&self.plugin_id)
    }

    /// 当前插件的缓存目录；目录创建失败或 id 非法时返回 `None`。
    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.paths.cache_dir(&self.plugin_id)
    }

    /// 当前插件的临时目录；目录创建失败或 id 非法时返回 `None`。
    pub fn tmp_dir(&self) -> Option<PathBuf> {
        self.paths.tmp_dir(&self.plugin_id)
    }
}

// ─── 结果 ──────────────────────────────────────────────────────────────────

/// 动作调用的结果。
///
/// 与框架无关：UI 和 CLI 都会使用该结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ActionOutcome {
    /// 结构化数据结果。
    Data(serde_json::Value),
    /// 人类可读的通知（非错误）。
    Notice { message: String },
    /// 执行期间发生错误。
    Error(ActionError),
    /// 纯文本结果。
    Text(String),
    /// URL 结果。
    Url(String),
    /// 文件结果。
    File(FileRef),
    /// 动作缺少必填输入，需要面板进入搜索模式收集。
    NeedsInput {
        /// 需要填写的字段名（与 `InputSchema` 字段一致）。
        field: String,
        /// 作用域名称（输入框左侧提示）。
        label: String,
        /// 输入框占位符。
        placeholder: String,
        /// 预填文本。
        prefill: String,
    },
    /// 请求打开一个 Surface（纯跳转请求：内容由目标 Surface 的处理器渲染）。
    OpenSurface {
        /// 目标 Surface 的 id（在所属插件内唯一）。
        surface_id: String,
        /// 打开 Surface 时携带的参数（如插件页的被查看插件 id）。
        #[serde(default)]
        params: std::collections::BTreeMap<String, String>,
    },
}

impl ActionOutcome {
    /// 构造「打开 Surface」请求（无参数）。
    ///
    /// 插件 handler 应使用此 helper；Surface 的首帧内容由目标 Surface 的
    /// 处理器渲染，运行时据此创建会话。
    pub fn open_surface(surface_id: impl Into<String>) -> Self {
        Self::OpenSurface {
            surface_id: surface_id.into(),
            params: std::collections::BTreeMap::new(),
        }
    }

    /// 构造「打开 Surface」请求（带参数）。
    ///
    /// 参数会传入 `SurfaceSession.params`，供宿主与原生视图读取
    /// （如插件页的被查看插件 id）。
    pub fn open_surface_with_params(
        surface_id: impl Into<String>,
        params: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self::OpenSurface {
            surface_id: surface_id.into(),
            params,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_keywords_dedups_and_trims() {
        let out = normalize_keywords(&[" gg ".into(), "google".into(), "gg".into()]);
        assert_eq!(out.unwrap(), vec!["gg".to_string(), "google".to_string()]);
    }

    #[test]
    fn normalize_keywords_rejects_out_of_range() {
        assert_eq!(normalize_keywords(&[]), Err(KeywordError::TooFew(0)));
        let six: Vec<String> = (0..6).map(|i| format!("k{i}")).collect();
        assert_eq!(normalize_keywords(&six), Err(KeywordError::TooMany(6)));
    }

    #[test]
    fn normalize_keywords_accepts_one_to_five() {
        assert_eq!(
            normalize_keywords(&["a".into()]).unwrap(),
            vec!["a".to_string()]
        );
        assert_eq!(
            normalize_keywords(&["a".into(), "b".into(), "c".into(), "d".into(), "e".into()])
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    fn keyword_max_is_five() {
        assert_eq!(KEYWORDS_MAX, 5);
    }

    #[test]
    fn normalize_allows_five_keywords() {
        let raw: Vec<String> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let normalized = normalize_keywords(&raw).expect("5 个应通过");
        assert_eq!(normalized.len(), 5);
    }

    #[test]
    fn normalize_rejects_six_keywords() {
        let raw: Vec<String> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        match normalize_keywords(&raw) {
            Err(KeywordError::TooMany(6)) => {}
            other => panic!("期望 TooMany(6)，实际 {:?}", other),
        }
    }

    #[test]
    fn effective_permissions_inherit_plugin_permissions_and_dedupe() {
        let mut descriptor = ActionDescriptor::new(
            ActionId::from_static("demo.action"),
            "Demo",
            vec!["demo".into()],
            ConcurrencyPolicy::Parallel,
        );
        descriptor.permissions = vec!["fs.read".into(), "network.http".into()];
        let effective =
            descriptor.effective_permissions(&["fs.read".into(), "clipboard.read".into()]);
        assert_eq!(
            effective,
            vec![
                "fs.read".to_string(),
                "clipboard.read".to_string(),
                "network.http".to_string()
            ]
        );
    }

    #[test]
    fn clipboard_image_input_round_trips() {
        let input = ActionInput::clipboard_image("image/png", vec![1, 2, 3, 4]);
        assert_eq!(input.kind, InputType::ClipboardImage);
        assert_eq!(input.image.as_ref().unwrap().mime, "image/png");
        assert_eq!(input.image.as_ref().unwrap().bytes, vec![1, 2, 3, 4]);
        let json = serde_json::to_string(&input).unwrap();
        let back: ActionInput = serde_json::from_str(&json).unwrap();
        assert_eq!(input, back);
    }

    #[test]
    fn old_action_input_without_image_still_decodes() {
        let input: ActionInput =
            serde_json::from_value(serde_json::json!({"kind":"PlainText","text":"hi"})).unwrap();
        assert_eq!(input, ActionInput::plain_text("hi"));
    }

    #[test]
    fn action_request_echo_defaults_to_ui_source() {
        let req = ActionRequest::new_echo("hello");
        assert_eq!(req.source, crate::execution::ActionSource::Ui);
    }

    #[test]
    fn action_request_echo_has_unique_invocation() {
        let a = ActionRequest::new_echo("test");
        let b = ActionRequest::new_echo("test");
        assert_ne!(a.invocation_id, b.invocation_id);
    }

    #[test]
    fn action_outcome_data_serializes() {
        let outcome = ActionOutcome::Data(serde_json::json!({"echo": "hello"}));
        let json = serde_json::to_string(&outcome).unwrap();
        assert!(json.contains("hello"));
    }

    #[test]
    fn action_outcome_round_trips() {
        let outcomes = vec![
            ActionOutcome::Data(serde_json::json!({"echo": "hi"})),
            ActionOutcome::Notice {
                message: "done".into(),
            },
            ActionOutcome::Error(ActionError::Cancelled),
        ];
        for outcome in outcomes {
            let json = serde_json::to_string(&outcome).unwrap();
            let back: ActionOutcome = serde_json::from_str(&json).unwrap();
            // 调试比较
            assert_eq!(format!("{outcome:?}"), format!("{back:?}"));
        }
    }

    #[test]
    fn open_surface_helper_is_pure_request() {
        let outcome = ActionOutcome::open_surface("info");
        assert!(matches!(
            outcome,
            ActionOutcome::OpenSurface { ref surface_id, .. } if surface_id == "info"
        ));
    }

    #[test]
    fn open_surface_with_params_keeps_params() {
        let outcome = ActionOutcome::open_surface_with_params(
            "demo.surface",
            [("plugin_id".to_string(), "demo".to_string())]
                .into_iter()
                .collect(),
        );
        match outcome {
            ActionOutcome::OpenSurface { surface_id, params } => {
                assert_eq!(surface_id, "demo.surface");
                assert_eq!(params["plugin_id"], "demo");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn open_surface_round_trips() {
        let outcome = ActionOutcome::open_surface_with_params(
            "info",
            [("k".to_string(), "v".to_string())].into_iter().collect(),
        );
        let json = serde_json::to_string(&outcome).unwrap();
        let back: ActionOutcome = serde_json::from_str(&json).unwrap();
        assert_eq!(outcome, back);
    }
}
