# flick-runtime

Flick 的动作运行时：负责**注册动作与插件、按输入搜索路由、调用动作、管理超时与取消、维护 Surface 会话、解析插件依赖与能力调用**。

本 crate 与框架无关，只依赖 `flick-domain`、`flick-plugin`、`flick-search`、Tokio / tokio-util、async-trait、tracing 与 serde_json；不依赖 GPUI、Iced、Portal、D-Bus 或 Unix Socket。因此 daemon、CLI 和无头测试可以共用同一个运行时。插件契约（`Plugin` / `ActionHandler` / `PluginLifecycle` / `SurfaceHandler` 等）在 `flick-plugin`，本 crate 在 [lib.rs:25](src/lib.rs#L25) 重导出，下游仍可从 `flick_runtime` 直接 import。

## 在架构中的位置

```
UI / CLI / 全局快捷键
    │  UiToHost（flick-domain::ui）
    ▼
flick-application :: ApplicationCoordinator ──► RuntimePort（窄接口）
    │                                              ▲
    │                                              │ 实现
    ▼                                              │
flick-daemon :: RuntimeAdapter ─────────────────────┘
    │
    ▼
flick-runtime（本 crate）
    ├─ ActionRegistry（候选枚举 / 依赖 / Surface handler / Provider）
    ├─ flick-search（评分、排序、合并、投影）
    └─ ActionHandler::invoke（flick-builtins / 各插件）
    │
    ▼
ActionOutcome（Data / Text / Url / File / OpenSurface / NeedsInput / Error） ──► UI
```

协调器只依赖 `RuntimePort`（[crates/flick-application/src/ports.rs:19](../flick-application/src/ports.rs#L19)），真正的实现在 [crates/flick-daemon/src/bootstrap.rs:27](../flick-daemon/src/bootstrap.rs#L27) 的 `RuntimeAdapter`，它把调用一字不差地转发给 `ActionRuntime`。

## 为什么设计这个 crate

- **对上**只暴露窄接口（`route_input` / `search_invoke` / `invoke` / `execution_event` / `cancel` / Surface 事件 / 能力解析），协调器不持有运行时内部状态。
- **对下**只依赖 `Plugin` / `ActionHandler` / `CapabilityHandler` trait，不关心动作来自内置还是第三方插件。
- 把最容易出错的**并发与取消**集中在一处：搜索阶段并行试探且不产生副作用，执行阶段处理用户取消与截止时间，Surface 按会话路由事件。
- 把**评分排序**放到独立的 `flick-search` 纯函数层，注册表只负责「枚举候选 + 注入 frecency」，见 [flick-search/README.md](../flick-search/README.md)。

## 启动装配

```text
ActionRuntime::new(host_info, paths)          // runtime.rs:186
  ├─ register_plugin(...)                     // runtime.rs:302（经 flick-plugin::validate_manifest 全量校验）
  ├─ resolve_dependencies()                   // runtime.rs:337（标记不可用插件并移除其动作）
  ├─ activate_all_plugins()                   // runtime.rs:319（激活失败仅 warn，不阻断）
  ├─ register_provider(...)                   // runtime.rs:953（插件动态搜索来源）
  └─ set_usage_store / set_settings_provider  // runtime.rs:220 / :229
```

内置插件通过 `flick_builtins::register_builtin` 完成同样的注册；外部插件经 `cargo xtask plugins sync` 生成的桥接 crate 聚合注册（见仓库根 `README.md` 的「外部插件」章节）。

## 一次请求的调用链

1. **搜索路由**：UI 的 `QueryChanged` → 协调器并行调用 [`route_input()`](src/runtime.rs#L372) 与 [`search_invoke()`](src/runtime.rs#L386)。
   - `route_input` → `ActionRegistry::search_input()`（[registry.rs:375](src/registry.rs#L375)）→ 收集候选 + `frecency_boost` → `flick-search::rank_candidates`（过滤 `Internal` 动作、按输入 facet 过滤、排序）→ 取前 `MAX_ACTION_RESULTS = 100`。
   - `search_invoke` 对所有 `search_invocable` 动作**并行**调用：`JoinSet` + 每个动作 **150ms** 硬超时（`SEARCH_INVOKE_TIMEOUT_MS`），来源标记 `SearchRoute`；新查询通过 [`begin_search_generation()`](src/runtime.rs#L448) 取消上一代（同代次复用令牌，不同代次先 `cancel()`）。
2. **执行调用**：UI 的 `Invoke` / 快捷键 / CLI 都构造 `InvocationRequest`，最终落到 [`invoke()`](src/runtime.rs#L500)：查注册表取 handler 与所属插件 id → 建立取消令牌（有父令牌则 `child_token()`）→ 登记 `ActiveGuard` → `tokio::spawn` 执行 → `tokio::select!` 三方竞速（handler 完成 / 截止时间 / 取消）。
3. **动作缺参**：handler 返回 `ActionOutcome::NeedsInput { field, label, placeholder, prefill }`，运行时原样返回，由 application 层转成 `InvocationResult::NeedsInput` 进入面板搜索模式，补齐后重新提交。
4. **打开 Surface**：返回 `OpenSurface` 时 [`backfill_open_surface()`](src/runtime.rs#L812) 生成 `SurfaceSessionId`、回填提供方 `plugin_id`、`params` 与 `needs_search`，调用插件 `on_open` 并登记会话；后续 [`surface_event()`](src/runtime.rs#L612) / [`surface_closed()`](src/runtime.rs#L638) 转发。
5. **执行项交互**：[`execution_event()`](src/runtime.rs#L464) 把执行项上的激活等事件交给**父 Action** 的 handler，固定 **30s** 超时；未实现或出错返回 `None` 并记日志。
6. **取消**：[`cancel()`](src/runtime.rs#L658) 只触发 `CancellationToken`（协作式）；超时/取消分支不会 `abort` handler 任务，任务被 detach 直到 handler 自己观察到令牌。
7. **能力调用**：[`resolve_capability()`](src/runtime.rs#L508) 按顺序门禁：能力存在 → 调用方声明依赖 → major 版本兼容 → `plugin_callable` → 提供方插件未失效 → `tokio::time::timeout(30s)` 执行，失败映射为 `CapabilityError`。
8. **动态 Provider 检索**：[`search_providers()`](src/runtime.rs#L1198) 并发执行命中触发词的动态搜索来源（网页搜索、应用列表），按 Grid 优先、id 升序合并。插件本身不再是搜索结果。

**线程 / 阻塞模型**：`tokio::spawn` + `tokio::select!` 异步编排；注册表读锁只在查找期间持有、不跨 `.await`；活动调用用 `tokio::sync::Mutex`，Surface 会话用 `RwLock`，宿主信息与插件目录构造时注入 `Arc`。能力与 Provider 注册表用 `std::sync::RwLock`，临界区内不做 I/O。

## 内部技术与架构细节

- **核心状态**：[`ActionRuntime`](src/runtime.rs#L137) = `{ registry: Arc<RwLock<ActionRegistry>>, active: Arc<tokio::sync::Mutex<HashMap<InvocationId, ActiveEntry>>>, host_info, surface_sessions: Arc<RwLock<HashMap<SurfaceSessionId, SurfaceSessionState>>>, search_cancel: std::sync::Mutex<Option<(QueryGeneration, CancellationToken)>>, settings/secrets, paths, catalog: Arc<RwLock<Arc<CatalogSnapshot>>>, providers: Arc<RwLock<ProviderRegistry>> }`。[`InvocationCore`](src/runtime.rs#L163) 是可 `Clone` 的 `'static` 最小上下文，供 `JoinSet` 克隆。
- **注册表**：[`ActionRegistry`](src/registry.rs#L32) 的 `entries` 按动作 id 索引，每条带 `plugin_id`；`manifests` 用 `BTreeMap` 保证依赖解析顺序确定；另有 `surface_handlers`（键为 `(plugin_id, surface_id)`）、`lifecycles`、`capabilities`、`dependency_status`、`unavailable`、`usage`。[`register_plugin()`](src/registry.rs#L114) 先经 `flick_plugin::validate_manifest` 全量校验并查 id 冲突，全部通过才写入（all-or-nothing）；[`register_action()`](src/registry.rs#L88) 供测试/嵌入场景挂单个动作（必要时补最小 manifest）；[`resolve_dependencies()`](src/registry.rs#L171) 委托 `flick_plugin::resolve_dependencies`，移除不可用插件的动作/handler/生命周期但**保留 manifest**（诊断需要区分「未安装」与「依赖不满足」），可重复调用（幂等）。
- **插件目录**：[`CatalogSnapshot`](src/catalog.rs#L15) 是注册表的不可变快照（插件 → 贡献），注册/依赖解析后刷新，仅通过 `ActionRuntime::catalog_snapshot()` 供宿主主页聚合使用；**不注入插件上下文**，插件无法枚举/读取已装插件（硬约束 C3）。
- **输入归一化**：[`normalize_path_input()`](src/runtime.rs#L63) 在调用入口只做一次 stat，把 `PathCandidate` 升级为 `File`；`SearchRoute` 跳过这一 I/O。`supported_inputs == [None]` 的动作不做归一化。
- **活动调用清理**：[`ActiveGuard`](src/runtime.rs#L99) 的 `Drop` 先 `try_lock` 同步移除；锁被占用时退化到 `Handle::spawn` 异步清理，避免 Drop 中 `.await`。
- **搜索评分**：全部在 `flick-search`。运行时只负责：按 `(plugin_id, action_id)` 稳定预排候选、注入 frecency（上限 180）、调用 `rank_candidates`、截断到 100。档位/字段/分类/拼音/合并规则见 [flick-search/README.md](../flick-search/README.md)。
- **结果归一化**：[`execution_route_items()`](src/runtime.rs#L982) 把数组展开为 `ExecutionItem`（分数统一 0.0，标题按 `title`/`name`/`label` 回退），丢弃 `Error` / `OpenSurface` 并 warn，单动作上限 `MAX_EXECUTION_ITEMS_PER_ACTION = 20`（[runtime.rs:19](src/runtime.rs#L19)）。
- **常量**：`SEARCH_INVOKE_TIMEOUT_MS = 150`（[runtime.rs:24](src/runtime.rs#L24)）、`MAX_ACTION_RESULTS = 100`（[registry.rs:17](src/registry.rs#L17)）、`MAX_EXECUTION_ITEMS_PER_ACTION = 20`（[runtime.rs:19](src/runtime.rs#L19)）。

## 公开 API / 核心类型

| 项目 | 位置 | 说明 |
| --- | --- | --- |
| `ActionRuntime` | [runtime.rs:137](src/runtime.rs#L137) | 运行时主体 |
| `ActionRuntime::new` | [runtime.rs:186](src/runtime.rs#L186) | 构造空运行时；必须注入 `host_info` 与 `paths` |
| `register_action` / `register_plugin` | [runtime.rs:288](src/runtime.rs#L288)、[runtime.rs:302](src/runtime.rs#L302) | 单动作挂到插件下 / 全量校验后注册插件 |
| `resolve_dependencies` / `activate_all_plugins` | [runtime.rs:337](src/runtime.rs#L337)、[runtime.rs:319](src/runtime.rs#L319) | 解析插件依赖 / 激活生命周期 |
| `route_input` / `route` | [runtime.rs:372](src/runtime.rs#L372)、[runtime.rs:364](src/runtime.rs#L364) | 新输入路由 / 旧关键词路由（兼容） |
| `search_invoke` / `begin_search_generation` | [runtime.rs:386](src/runtime.rs#L386)、[runtime.rs:448](src/runtime.rs#L448) | 搜索阶段并行试探 / 取消上一代 |
| `invoke` / `cancel` | [runtime.rs:500](src/runtime.rs#L500)、[runtime.rs:658](src/runtime.rs#L658) | 执行动作（select! 竞速）/ 协作式取消 |
| `execution_event` | [runtime.rs:464](src/runtime.rs#L464) | 执行项事件（固定 30s 超时） |
| `resolve_capability` | [runtime.rs:508](src/runtime.rs#L508) | 能力调用门禁（存在/依赖/版本/可调用/可用/30s） |
| `open_surface` / `surface_event` / `surface_closed` | [runtime.rs:568](src/runtime.rs#L568)、[runtime.rs:612](src/runtime.rs#L612)、[runtime.rs:638](src/runtime.rs#L638) | Surface 会话开启与事件转发 |
| `search_providers` / `register_provider` | [runtime.rs:1198](src/runtime.rs#L1198)、[runtime.rs:953](src/runtime.rs#L953) | 动态 Provider |
| `InvocationHandle` | [invocation.rs:13](src/invocation.rs#L13) | 跟踪运行中调用：取消 / 等待 / `abort` |
| `ActionRegistry` | [registry.rs:32](src/registry.rs#L32) | 注册表：动作 / 插件 / Surface / 生命周期 / 能力 / 依赖 / 使用统计 |
| `register_plugin` / `resolve_dependencies` | [registry.rs:114](src/registry.rs#L114)、[registry.rs:171](src/registry.rs#L171) | 注册与依赖解析实现 |
| `search_input` / `search` | [registry.rs:375](src/registry.rs#L375)、[registry.rs:325](src/registry.rs#L325) | 新输入评分 / 旧关键词召回 |
| `MAX_ACTION_RESULTS` | [registry.rs:17](src/registry.rs#L17) | 搜索结果上限 100 |
| `MAX_EXECUTION_ITEMS_PER_ACTION` | [runtime.rs:19](src/runtime.rs#L19) | 单动作执行项上限 20 |
| `SEARCH_INVOKE_TIMEOUT_MS` | [runtime.rs:24](src/runtime.rs#L24) | 搜索阶段调用超时 150ms |

`lib.rs` 从 `flick-plugin` 重导出 `ActionHandler` / `ActionSpec` / `CapabilityHandler` / `CapabilitySpec` / `DependencyResolution` / `Plugin` / `PluginLifecycle` / `PluginRegistrationError` / `PluginRuntimeError` / `PluginUiFactory` / `SurfaceError` / `SurfaceHandler` / `SurfaceSession` / `validate_manifest`，下游无需直接依赖 `flick-plugin`。

## 模块 / 文件清单

| 文件 | 职责 |
| --- | --- |
| [src/lib.rs](src/lib.rs) | crate 根：模块声明与公共 API 重导出 |
| [src/invocation.rs](src/invocation.rs) | `InvocationHandle`：外部跟踪运行中调用的句柄 |
| [src/registry.rs](src/registry.rs) | `ActionRegistry`：注册、依赖解析、Surface/能力查找、搜索入口（含单测） |
| [src/catalog.rs](src/catalog.rs) | `CatalogSnapshot`：注册表快照 → 插件贡献（插件页读取） |
| [src/runtime.rs](src/runtime.rs) | `ActionRuntime`：路由 / 调用 / 取消 / Surface / 能力 / Provider 编排（含单测） |
| [tests/runtime_contract.rs](tests/runtime_contract.rs) | 路由 + 执行、取消、未知动作等主干契约 |
| [tests/search_invoke_contract.rs](tests/search_invoke_contract.rs) | 搜索阶段执行与执行项展开 |
| [tests/search_limits.rs](tests/search_limits.rs) | 结果数量上限 |
| [tests/surface_runtime.rs](tests/surface_runtime.rs) | Surface 会话回填与事件转发 |
| [tests/surface_registry.rs](tests/surface_registry.rs) | `(plugin_id, surface_id)` 处理器注册 |
| [tests/plugin_registry.rs](tests/plugin_registry.rs) | 注册校验错误 |
| [tests/lifecycle_contract.rs](tests/lifecycle_contract.rs) | 启动激活插件 |
| [tests/capability_runtime.rs](tests/capability_runtime.rs) | 能力调用门禁 |
| [tests/settings_injection.rs](tests/settings_injection.rs) | 设置注入 |
| [tests/paths_injection.rs](tests/paths_injection.rs) | 插件目录注入 |

## 测试与常用命令

```bash
cargo test -p flick-runtime
cargo test -p flick-runtime --test runtime_contract
cargo test -p flick-runtime --test capability_runtime
cargo check -p flick-runtime
cargo doc -p flick-runtime --open
```

## 与其他 crate 的关系

- `flick-domain`：`ActionDescriptor` / `ActionRequest` / `ActionOutcome` / `InputContext` / `RouteItem` / `PluginManifest` / `CapabilityRequest` 等类型。
- `flick-plugin`：插件与动作契约（`Plugin` / `ActionHandler` / `CapabilityHandler` / `SurfaceHandler` / 校验函数），本 crate 根上重导出。
- `flick-search`：评分、排序、执行项合并与 `SearchResult` 投影。
- `flick-application` / `flick-daemon`：协调器依赖 `RuntimePort`，daemon 的 `RuntimeAdapter` 转发到 `ActionRuntime`。
- `flick-builtins` / 第三方插件：都实现同一个 `Plugin`，内置插件没有特权通道。
