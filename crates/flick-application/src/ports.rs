//! 应用层的窄端口 trait。
//!
//! 这些 trait 将协调器与具体的 Runtime 和 UI 实现解耦。
//! 适配器（flick-runtime、flick-shell-gpui、flick-ipc）提供具体实现，
//! 测试则提供伪造实现。

use async_trait::async_trait;
use flick_domain::{
    ActionId, ActionInput, ActionOutcome, ActionRequest, DependencyStatus, ExecutionEventKind,
    HostToUi, InputContext, InputFacet, InputType, InvocationId, QueryGeneration, RouteItem,
    SurfaceSessionId,
};

/// 对 Flick Runtime 的路由与调用能力的抽象。
///
/// 协调器响应 UI 事件时调用这些方法。
/// 实现位于适配器 crate 中（例如 `flick-runtime`）。
#[async_trait]
pub trait RuntimePort: Send + Sync {
    /// 将用户查询路由到候选动作。
    async fn route(&self, query: &str, input_kind: InputType) -> Vec<RouteItem>;

    /// 按完整输入上下文路由；默认回退到旧的 `route`，便于测试替身逐步迁移。
    async fn route_input(&self, context: &InputContext) -> Vec<RouteItem> {
        let file_count = context
            .facets
            .iter()
            .filter(|facet| matches!(facet, InputFacet::File { .. }))
            .count();
        let input_kind = if context.has_facet(flick_domain::InputFacetKind::ClipboardImage) {
            InputType::ClipboardImage
        } else if file_count > 1 {
            InputType::Files
        } else if file_count == 1 {
            InputType::PathCandidate
        } else {
            InputType::PlainText
        };
        self.route(&context.raw_text, input_kind).await
    }

    /// 搜索阶段执行：对当前代次的所有 `search_invocable` Action 并行调用，
    /// 并把结果归一化为 `RouteItemKind::Execution` 候选。
    ///
    /// `generation` 用于取消：新代次进来时 Runtime 会取消旧代次的在途调用。
    /// `input` 是完整输入（含 `files` / `image`），不再只传文本。
    /// 默认实现返回空列表，便于只实现路由能力的测试替身；生产适配器应转发
    /// Runtime 的 `search_invoke`。
    async fn search_invoke(
        &self,
        _generation: QueryGeneration,
        _input: ActionInput,
    ) -> Vec<RouteItem> {
        Vec::new()
    }

    /// 检索插件本身（插件行候选）。
    ///
    /// 与动作路由一起在首屏返回，因此是同步于 `Routes` 的纯内存操作。
    /// 默认返回空列表，便于只关心动作的测试替身。
    async fn search_plugins(&self, _context: &InputContext) -> Vec<flick_domain::SearchResult> {
        Vec::new()
    }

    /// 注入使用频率存储，用于搜索结果里的 frecency 加成。
    ///
    /// 默认实现忽略该存储（测试替身无需关心 frecency）。
    fn set_usage_store(&self, _store: std::sync::Arc<dyn flick_domain::UsageStore>) {}

    /// 把 Execution 项的激活事件交给父 Action 处理。
    ///
    /// `input` 是产生该条目那次查询的输入（附件随代次由协调器保管）。
    /// 返回 `None` 表示父 Action 未实现该事件（no-op）。默认实现即 no-op。
    async fn execution_event(
        &self,
        _parent_action_id: ActionId,
        _item_id: &str,
        _event: ExecutionEventKind,
        _input: ActionInput,
    ) -> Option<ActionOutcome> {
        None
    }

    /// 执行动作请求并返回结果。
    ///
    /// 返回 [`flick_domain::InvokeOutcome`]：动作若请求打开 Surface，实现方
    /// 应完成渲染并返回 `SurfaceOpened`。
    async fn invoke(&self, request: ActionRequest) -> flick_domain::InvokeOutcome;

    /// 执行动作请求但**不打开窗口**。
    ///
    /// 动作返回 `ActionOutcome::OpenSurface` 时，实现方应原样回传
    /// （保留 `surface_id` 与 `params`），不要创建 Surface 会话。
    /// 默认实现回退到 [`RuntimePort::invoke`]，便于测试替身逐步迁移。
    async fn invoke_data_only(&self, request: ActionRequest) -> flick_domain::InvokeOutcome {
        self.invoke(request).await
    }

    /// 尝试取消正在进行的调用。
    ///
    /// 如果找到了该调用并已发出取消信号，则返回 `true`；
    /// 如果它已完成或未知，则返回 `false`。
    async fn cancel(&self, invocation_id: InvocationId) -> bool;

    /// 直接打开一个 Surface（`InvocationTarget::Surface`）。
    ///
    /// 默认返回错误，便于只实现 Action 能力的测试替身。
    async fn open_surface(
        &self,
        plugin_id: &str,
        surface_id: &str,
        _params: &std::collections::BTreeMap<String, String>,
    ) -> Result<flick_domain::SurfaceOpen, String> {
        Err(format!("未注册的 Surface：{plugin_id}:{surface_id}"))
    }

    /// 从指定来源 Surface 打开另一个 Surface。
    ///
    /// 默认实现忽略来源并回退到 `open_surface`，便于测试替身逐步迁移；
    /// 真实实现（`RuntimeAdapter`）会转发给支持来源的运行时方法。
    async fn open_surface_from(
        &self,
        _origin: Option<SurfaceSessionId>,
        plugin_id: &str,
        surface_id: &str,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<flick_domain::SurfaceOpen, String> {
        self.open_surface(plugin_id, surface_id, params).await
    }

    /// 关闭一个 Surface 会话（幂等）。
    async fn surface_closed(&self, session: SurfaceSessionId);

    /// 返回该插件声明的依赖解析结果。
    ///
    /// 默认返回空，便于测试替身逐步迁移；真实实现由
    /// `RuntimeAdapter` 转发给 `ActionRuntime`。
    async fn dependency_status(&self, _plugin_id: &str) -> Vec<DependencyStatus> {
        Vec::new()
    }

    /// 返回所有已注册插件 id（升序）。
    ///
    /// 默认返回空，供测试替身省略。
    async fn registered_plugin_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

/// 协调器发出的 `HostToUi` 事件的接收器。
///
/// UI 外壳（GPUI）或测试框架实现此 trait 以接收
/// 来自应用层的消息。
pub trait HostEventSink: Send + Sync {
    /// 向 UI 发送单个事件。
    fn send(&self, event: HostToUi);
}
