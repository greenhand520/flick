//! 搜索后端抽象：切换系统 / 桌面环境只换后端。
//!
//! 前端（Provider、`file_search` 界面）只认识 [`FileSearchBackend`] 与
//! [`FileHit`]，不关心底层是 D-Bus、本地进程还是 HTTP 索引：
//!
//! - GNOME：`org.freedesktop.LocalSearch3`（`local_search` 模块，D-Bus +
//!   Tracker SPARQL endpoint；只用 Unix 会话总线，按平台条件编译）；
//! - Windows：Everything 之类只需要在本模块新增一个文件，实现 trait 后
//!   [`BackendRegistry::with_defaults`] 里注册即可，前端零改动；
//! - 其它桌面：同理。
//!
//! 宿主进程里只建一份 [`BackendSlot`]（进程级单例，见
//! [`backend_slot`]），Provider 与搜索界面共用同一个后端实例。

#[cfg(unix)]
pub mod local_search;

/// 当前平台可用的本地搜索后端（按优先级）。
///
/// 新增平台后端时在这里追加：Windows 可以放 Everything（es 协议 / HTTP），
/// 其它桌面同理；前端（Provider、界面）不需要任何改动。
#[cfg(unix)]
pub fn platform_backends() -> Vec<Arc<dyn FileSearchBackend>> {
    vec![Arc::new(local_search::LocalSearchBackend::new())]
}

/// 非 unix 平台暂无内置后端：`BackendRegistry` 仍可注册自定义实现
/// （例如以后给 Windows 加 Everything），界面在候选为空时会明确提示。
#[cfg(not(unix))]
pub fn platform_backends() -> Vec<Arc<dyn FileSearchBackend>> {
    Vec::new()
}

use std::sync::{Arc, LazyLock, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::model::FileHit;
use super::types::FileType;

#[cfg(unix)]
pub use local_search::LocalSearchBackend;

/// 一次搜索请求（与后端协议无关）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileQuery {
    /// 用户输入的文件名片段（已剥掉触发词）。
    pub text: String,
    /// 结果必须命中的扩展名（小写、不带点）；空表示不限。
    ///
    /// 只用于「结果必须是文件」的约束——文件夹不参与扩展名过滤，
    /// 类型筛选由前端按 [`FileHit`] 判定（用户可随时改配置）。
    #[serde(default)]
    pub exts: Vec<String>,
    /// 最多要多少条。
    pub limit: usize,
}

impl FileQuery {
    /// 是否限定为某种文件（非文件夹）。
    pub fn restricts_to_files(&self) -> bool {
        !self.exts.is_empty()
    }
}

/// 把选中的类型折算成后端可用的扩展名约束。
///
/// - `None`（全部）或选中「文件夹」→ 不约束；
/// - 其它类型 → 其扩展名并集。
pub fn query_exts(selected: Option<&FileType>) -> Vec<String> {
    match selected {
        Some(file_type) if !file_type.is_folder() => file_type.exts.clone(),
        _ => Vec::new(),
    }
}

/// 后端错误（对界面友好的一句话）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendError {
    /// 后端 id（未确定后端时为 `None`）。
    pub backend: Option<String>,
    /// 人类可读的原因。
    pub message: String,
}

impl BackendError {
    /// 构造。
    pub fn new(backend: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            backend: Some(backend.into()),
            message: message.into(),
        }
    }

    /// 没有可用后端。
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            backend: None,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BackendError {}

/// 文件搜索后端。
///
/// 实现约定：
/// - [`probe`](Self::probe) 要便宜（一次 D-Bus 调用 / 一次本地检查），供
///   激活期与「重新探测」使用；
/// - [`search`](Self::search) 是异步的，调用方在后台任务里等它；
/// - 结果只需「大致按相关度排好」，前端会再排一次。
#[async_trait]
pub trait FileSearchBackend: Send + Sync {
    /// 稳定 id（写进配置 / 日志），如 `local-search3`。
    fn id(&self) -> &'static str;

    /// 界面展示名，如「GNOME 本地索引」。
    fn label(&self) -> &'static str;

    /// 探测可用性。
    async fn probe(&self) -> Result<(), BackendError>;

    /// 搜索。
    async fn search(&self, query: &FileQuery) -> Result<Vec<FileHit>, BackendError>;

    /// 后端能给的命中总数（拿不到时保持 `None`）。
    async fn total(&self, _query: &FileQuery) -> Option<u64> {
        None
    }
}

/// 后端注册表：全部候选 + 当前生效的那个。
#[derive(Default)]
pub struct BackendRegistry {
    /// 已注册的候选（按注册顺序尝试）。
    candidates: RwLock<Vec<Arc<dyn FileSearchBackend>>>,
    /// 当前生效的后端（探测成功后写入）。
    active: RwLock<Option<Arc<dyn FileSearchBackend>>>,
}

impl BackendRegistry {
    /// 空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 生产注册表：按桌面环境注册全部可用后端。
    ///
    /// Windows / 其它桌面的后端在这里追加即可（例如：
    /// `#[cfg(windows)] registry.register(Arc::new(EverythingBackend::new()));`）。
    pub fn with_defaults() -> Self {
        let registry = Self::new();
        for backend in platform_backends() {
            registry.register(backend);
        }
        registry
    }

    /// 注册一个候选后端（重复 id 忽略）。
    pub fn register(&self, backend: Arc<dyn FileSearchBackend>) {
        let mut guard = self
            .candidates
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard.iter().any(|known| known.id() == backend.id()) {
            return;
        }
        guard.push(backend);
    }

    /// 已注册的后端 id（诊断 / 测试用）。
    pub fn candidate_ids(&self) -> Vec<&'static str> {
        self.candidates
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .map(|backend| backend.id())
            .collect()
    }

    /// 已注册后端的显示名（界面上「谁没就绪」要说清楚）。
    pub fn candidate_labels(&self) -> Vec<String> {
        self.candidates
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .map(|backend| backend.label().to_string())
            .collect()
    }

    /// 逐个探测，返回第一个可用的后端。
    pub async fn probe(&self) -> Result<Arc<dyn FileSearchBackend>, BackendError> {
        let candidates = self
            .candidates
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let mut last_error = None;
        for backend in &candidates {
            match backend.probe().await {
                Ok(()) => {
                    self.set_active(Some(backend.clone()));
                    return Ok(backend.clone());
                }
                Err(error) => last_error = Some(error),
            }
        }
        self.set_active(None);
        Err(last_error.unwrap_or_else(|| BackendError::unavailable("没有注册任何搜索后端")))
    }

    /// 放弃当前生效的后端（下次探测重新选择）。
    pub fn clear_active(&self) {
        self.set_active(None);
    }

    /// 当前生效的后端。
    pub fn active(&self) -> Option<Arc<dyn FileSearchBackend>> {
        self.active
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn set_active(&self, backend: Option<Arc<dyn FileSearchBackend>>) {
        *self
            .active
            .write()
            .unwrap_or_else(|poison| poison.into_inner()) = backend;
    }
}

/// 进程级后端槽位：首次使用时探测，之后复用；可手动放弃后重探。
pub struct BackendSlot {
    /// 后端注册表。
    registry: Arc<BackendRegistry>,
    /// 探测中互斥（避免并发重复探测）。
    probing: tokio::sync::Mutex<()>,
    /// 最近一次探测失败的原因：界面据此显示「<后端名> 不可用：<原因>」。
    last_error: std::sync::Mutex<Option<BackendError>>,
}

impl Default for BackendSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl BackendSlot {
    /// 用生产注册表构造。
    pub fn new() -> Self {
        Self::with_registry(Arc::new(BackendRegistry::with_defaults()))
    }

    /// 用给定注册表构造（测试注入 mock 后端）。
    pub fn with_registry(registry: Arc<BackendRegistry>) -> Self {
        Self {
            registry,
            probing: tokio::sync::Mutex::new(()),
            last_error: std::sync::Mutex::new(None),
        }
    }

    /// 后端注册表。
    pub fn registry(&self) -> Arc<BackendRegistry> {
        self.registry.clone()
    }

    /// 最近一次探测失败的原因（探测成功后清空）。
    pub fn last_error(&self) -> Option<BackendError> {
        self.last_error
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// 记录探测结果。
    fn remember(&self, result: &Result<Arc<dyn FileSearchBackend>, BackendError>) {
        let mut slot = self
            .last_error
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *slot = result.as_ref().err().cloned();
    }

    /// 取当前后端；还没探测就探测一次。
    pub async fn activate(&self) -> Result<Arc<dyn FileSearchBackend>, BackendError> {
        if let Some(active) = self.registry.active() {
            return Ok(active);
        }
        let _guard = self.probing.lock().await;
        if let Some(active) = self.registry.active() {
            return Ok(active);
        }
        let result = self.probe_fresh().await;
        self.remember(&result);
        result
    }

    /// 当前已确定的后端（不触发探测）。
    pub fn current(&self) -> Option<Arc<dyn FileSearchBackend>> {
        self.registry.active()
    }

    /// 放弃当前后端，下次 [`activate`](Self::activate) 重新探测。
    pub async fn reset(&self) -> Result<Arc<dyn FileSearchBackend>, BackendError> {
        let _guard = self.probing.lock().await;
        self.registry.clear_active();
        let result = self.probe_all().await;
        self.remember(&result);
        result
    }

    /// 重新探测全部候选：成功就切换；全部失败时**保留**原来的后端
    /// （界面偶发的探测失败不该让文件搜索功能整体停摆）。
    async fn probe_all(&self) -> Result<Arc<dyn FileSearchBackend>, BackendError> {
        let previous = self.registry.active();
        match self.registry.probe().await {
            Ok(backend) => Ok(backend),
            Err(error) => match previous {
                Some(backend) => {
                    self.registry.set_active(Some(backend.clone()));
                    Ok(backend)
                }
                None => Err(error),
            },
        }
    }

    /// 不传回旧后端的重新探测（首次激活用）。
    async fn probe_fresh(&self) -> Result<Arc<dyn FileSearchBackend>, BackendError> {
        self.registry.probe().await
    }
}

/// 进程级共享后端槽位（Provider 与搜索界面共用一个实例）。
pub fn backend_slot() -> Arc<BackendSlot> {
    static SHARED: LazyLock<Arc<BackendSlot>> = LazyLock::new(|| Arc::new(BackendSlot::new()));
    SHARED.clone()
}

/// 便捷：取进程级后端（必要时探测）。
pub async fn shared_backend() -> Result<Arc<dyn FileSearchBackend>, BackendError> {
    backend_slot().activate().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct MockBackend {
        /// 是否可用。
        available: bool,
        /// 返回的命中。
        hits: Vec<FileHit>,
        /// 收到的请求。
        seen: Arc<std::sync::Mutex<Vec<FileQuery>>>,
    }

    #[async_trait]
    impl FileSearchBackend for MockBackend {
        fn id(&self) -> &'static str {
            "mock"
        }

        fn label(&self) -> &'static str {
            "Mock"
        }

        async fn probe(&self) -> Result<(), BackendError> {
            if self.available {
                Ok(())
            } else {
                Err(BackendError::new(self.id(), "不可用"))
            }
        }

        async fn search(&self, query: &FileQuery) -> Result<Vec<FileHit>, BackendError> {
            self.seen.lock().unwrap().push(query.clone());
            Ok(self.hits.clone())
        }
    }

    #[tokio::test]
    async fn slot_activates_first_available_backend() {
        let registry = Arc::new(BackendRegistry::new());
        registry.register(Arc::new(MockBackend {
            available: false,
            hits: vec![],
            seen: Arc::default(),
        }));
        // 平台后端依赖运行环境（装了 LocalSearch3 的机器上它可用），这里只
        // 断言注册顺序与「全部不可用时报错」两条不随环境变化的性质。
        for backend in platform_backends() {
            registry.register(backend);
        }
        let slot = BackendSlot::with_registry(registry.clone());
        assert_eq!(registry.candidate_ids()[0], "mock");
        match slot.activate().await {
            Ok(backend) => assert_eq!(backend.id(), platform_backends()[0].id()),
            Err(error) => {
                assert!(error.backend.is_some(), "应带上最后一个后端的原因");
                assert_eq!(registry.candidate_ids()[0], "mock");
            }
        }
    }

    #[tokio::test]
    async fn slot_reuses_active_backend() {
        let registry = Arc::new(BackendRegistry::new());
        registry.register(Arc::new(MockBackend {
            available: true,
            hits: vec![FileHit::from_path("/tmp/a.txt".into())],
            seen: Arc::default(),
        }));
        let slot = BackendSlot::with_registry(registry);
        let backend = slot.activate().await.expect("可用");
        assert_eq!(backend.id(), "mock");
        assert_eq!(slot.activate().await.expect("复用").id(), "mock");
    }

    #[test]
    fn query_exts_skips_folder_and_all() {
        let types = super::super::types::builtin_types();
        assert!(query_exts(None).is_empty());
        let folder = types.iter().find(|t| t.is_folder()).unwrap();
        assert!(query_exts(Some(folder)).is_empty());
        let pdf = types.iter().find(|t| t.id == "pdf").unwrap();
        assert_eq!(query_exts(Some(pdf)), vec!["pdf"]);
    }
}
