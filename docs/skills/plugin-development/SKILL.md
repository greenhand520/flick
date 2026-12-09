---
name: plugin-development
description: 为 Flick 开发内置或外部（plugins.toml）插件时使用。覆盖 Plugin/ActionHandler/SearchProvider/NativeSurfaceFactory/Capability 契约、manifest 与设置声明、依赖声明（C3）、xtask 桥接流程、测试与常见陷阱。触发词：开发插件、写插件、plugin、plugins.toml、flick-plugin、ActionHandler、SearchProvider、NativeSurfaceFactory。
---

# Flick 插件开发 Skill

> 完整参考文档见仓库 `docs/plugin-development.md`。本 skill 是执行摘要 + 操作流程 + 自查清单。
> 本仓库硬约束：构建前缀 `CARGO_HOME=/mnt/LinuxData/Projects/flick/.cargo-home CARGO_TARGET_DIR=/mnt/LinuxData/Projects/flick/target`；提交时用显式路径 `git add <file...>` 后 `git commit -m "..." -- <file...>`，**禁止 `git add .`/`-A`/`--all`**；不提交 `docs/`、`flick_obsidian_docs`、`.superpowers/`、各 crate `README.md`；不新增 crates.io 依赖；新增 struct/field/fn 补中文注释；日志与异常信息用英文。

## 何时用

- 要给 Flick 增加一个动作/命令；
- 要用 `plugins/plugins.toml` 接入一个独立的外部 Rust 插件；
- 要给插件写动态搜索 Provider、原生 GPUI Surface、或对外 Capability；
- 要排查插件注册失败（`NamespaceViolation` / `NoActions` / `InvalidManifest` 等）。

## 先分清两种形态

| | 内置插件 | 外部插件 |
| --- | --- | --- |
| 位置 | `crates/flick-builtins/src/*.rs`（动作与数据） | 独立仓库 → `plugins/<name>/` |
| 原生视图 | `crates/flick-builtins-gui`（仅 GPUI 工厂） | 插件桥接层 `native_factories()`（`native = true`） |
| 依赖 | `flick-runtime`（re-export 契约） | `flick-plugin`（+ 按需 `flick-domain`） |
| `PluginKind` | `BuiltInRust` | `ExtRust` |
| 注册 | `register_builtin` 中 `runtime.register_plugin(&X).await?`，末尾统一 `resolve_dependencies()` | `plugins/plugins.toml` + `cargo xtask plugins sync` |
| 生成物 | 无 | `plugin-bridges/`（**不要手改**） |

## 操作流程（内置插件）

1. 新建 `crates/flick-builtins/src/my_plugin.rs`。
2. `use flick_runtime::{ActionHandler, ActionSpec, Plugin};`（及需要的 `flick_domain::…`）。
3. 实现 `ActionHandler`：
   ```rust
   #[async_trait::async_trait]
   impl ActionHandler for MyHandler {
       async fn invoke(&self, request: ActionRequest, ctx: PluginContext)
           -> Result<ActionOutcome, ActionError> {
           if request.input.kind != InputType::PlainText {
               return Err(ActionError::InvalidInput { message: "only plain-text input".into() });
           }
           Ok(ActionOutcome::Text(request.input.text.clone()))
       }
   }
   ```
4. 实现 `Plugin`：`manifest()`（id/name/**author 非空**/version/kind/profile/...）+ `actions()`（≥1 个 `ActionSpec`）。
5. 在 `crates/flick-builtins/src/lib.rs` 加 `pub mod my_plugin;` 并在 `register_builtin` 注册。
6. 需要视图时，在 `crates/flick-builtins-gui/src/` 写 `NativeSurfaceFactory` 并挂到 `register_native`（动作与数据仍留在 `flick-builtins`）。
7. 验证：`cargo test -p flick-builtins` + `cargo check --workspace --all-targets`。

## 操作流程（外部插件）

1. 插件仓库放到 `plugins/<name>/`（或在 tables 里给 `url`/`branch`/`rev` 让它自动 clone）。
2. `plugins/plugins.toml` 增加：
   ```toml
   [plugin.<name>]
   path = "plugins/<name>"
   crate_dir = "crates/<crate>"     # 留空自动探测
   plugins = ["MyPlugin"]           # 实现 Plugin 的类型名
   url = "https://…/…git"
   branch = "main"                  # 跟随分支（未配置 rev 时生效）
   rev = "<commit>"                 # 固定版本；配置后忽略 branch
   enabled = true
   native = false                   # 导出原生 GPUI 工厂时设 true
   ```
3. `cargo xtask plugins sync`  → 生成 `plugin-bridges/flick-plugin-bridge-<name>/` 并重写聚合入口 `flick-plugin-register/src/lib.rs`。
4. `cargo build -p flick-daemon`。
5. `cargo xtask plugins test`（逐插件测试）；CI 用 `cargo xtask plugins --check`。
6. 插件 crate 的 `Cargo.toml` 只需 `flick-plugin`（源自本仓库 git/path），必要时 `flick-domain`、`async-trait`。

## 关键契约（速查）

- `Plugin`：`manifest()`, `actions()`，可选 `lifecycle()`, `capabilities()`, `search_providers()`。**没有 Surface 方法**：Surface 由宿主侧 `NativeSurfaceRegistry` 按 `(plugin_id, surface_id)` 注册原生工厂。
- `ActionHandler`：`invoke(request, ctx)`；可选 `execution_event(parent_action_id, item_id, event, input, ctx)`（执行项点击）。
- `SearchProvider`：`descriptor() -> &SearchProviderDescriptor`，`search(&InputContext, &ConfigSnapshot) -> Vec<SearchResult>`；**每行必须带 `target: InvocationTarget`**。设置不要缓存在 Provider 里，用入参快照（`search_providers()` 在注册期跑，那时拿不到设置）。
- `NativeSurfaceFactory`：`create(init, cx) -> NativeSurface`（`crates/flick-ui/src/native.rs`）；`NativeSurfaceInit` 带 `params` / `theme_snapshot` / `style` / `host` / `data` / `from_*`；`NativeSurfaceHost` 提供 `close` / `navigate` / `back` / `resize` / `notice`。声明式 Surface（`SurfaceNode`/`SurfaceHandler`/`SurfaceReply`）**已整体删除**。
- `ctx.cancellation`：领域层 `Cancellation` trait（无 tokio），方法 `cancel()` / `is_cancelled()` / `cancelled().await`；长任务轮询它并返回 `ActionError::Cancelled`。
- `ctx.theme()`：每次调用期由宿主刷新，返回 `ThemeMode::{Dark, Light}`；**不要缓存**。
- `ctx.data_get/set/delete/list/clear`：按 `plugin_id` 隔离的私有键值存储；未注入时返回 `PluginDataError::Unavailable`（当「不持久化」处理，不要当致命错误）。
- `ctx.platform()`：宿主注入的平台能力（`PluginPlatform`），提供 `host_info()`（启动期宿主信息快照，返回同一 `Arc`）、`notify(body)` 与 `open_url(url)`；可能为 `None`（如单元测试），需降级。`HostInfo` 由 `flick_plugin::HostInfo` 转出；外部插件不要自己 `#![cfg(target_os)]` 拼命令；内置插件可直接用 `flick_platform::open_url`。
- `CapabilityHandler`：`invoke(CapabilityRequest, ctx) -> Result<CapabilityResponse, CapabilityError>`。
- `PluginLifecycle`：`activate(ctx)`（一次性初始化放这里，此时 `ctx.settings()` 与 `ctx.data_store()` 已就绪）、`deactivate()`（宿主退出时调用）、`on_settings_changed(snapshot)`（设置变更提示，默认空实现）、`idle_timeout()`。

## 数据与执行语义

- `ActionOutcome`：`Data(json)` / `Text` / `Notice` / `Url` / `File` / `NeedsInput{field,label,placeholder,prefill}` / `OpenSurface{surface_id,params}`（**纯跳转请求，不带 content**）/ `Error`。运行时把 `OpenSurface` 渲染后以 `InvokeOutcome::SurfaceOpened(SurfaceOpen)` 返回。
- `search_invocable = true` 的动作：搜索期被调用，`Data`（JSON 数组，元素 `{"id","title","subtitle","icon"}`）归一化为执行项；点击时 `execution_event` 收到 `item_id` 与**原始查询 input**（可拿附件 `files`）。
- `InputType`：`PlainText|Url|PathCandidate|MathExpression|File|Files|ClipboardImage|None`；多文件放 `ActionInput.files`。
- 缺参数 → `ActionOutcome::NeedsInput{…}` 让面板收集后再次 invoke。

## Surface：只有原生 GPUI 视图

- **打开方式**：动作返回 `ActionOutcome::open_surface("surface.id")` 或 `open_surface_with_params("surface.id", params)`。这只是「请求打开」，运行时按 `(plugin_id, surface_id)` 建会话，外壳用工厂 `create` 视图。
- **视图来源**：外部插件 crate 导出 `native_factories() -> Vec<(plugin_id, surface_id, Arc<dyn NativeSurfaceFactory>)>` 并在 `plugins.toml` 设 `native = true`；内置插件把工厂放 `flick-builtins-gui` 并挂到 `register_native`。原生视图**不能跨 IPC**，只在进程内可用。
- **主题**：创建时读 `NativeSurfaceInit.theme_snapshot`（优先）/`style`，热更新走 `NativeSurface::apply_theme` 或 `apply_theme_snapshot` 回调；**不要缓存主题**。
- **宿主动作**：`NativeSurfaceHost` 提供 `close` / `navigate(plugin_id, surface_id, params)` / `back` / `resize(position, size)` / `notice(message)`。`resize`/`notice` 内部 `cx.defer`，不要在 `render` 里无条件调 `resize`。
- **导航**：`host.navigate` 的 `plugin_id` 必填，`surface_id` 只在该插件内唯一。返回栈由宿主维护，插件不持有栈。
- **未注册的 Surface**：运行时仍会建会话，外壳渲染「页面不可用」占位并发 `UiToHost::SurfaceNotFound` 事件（守护进程负责转成桌面通知）。
- 面板内的 Surface 可被用户分离成独立窗口，宿主会重新 `create` 视图，插件不需要写分支。
- **`Plugin::ui()` 不要实现**：它只是早期 Plan 的占位 trait，Surface 一律走 `NativeSurfaceRegistry` 注册的原生工厂。

## 设置读取

- 声明在 `manifest.settings: Vec<SettingDecl>`（key 为命名空间内短 key；`secret=true` 走密文）。
- 读取：`ctx.settings().bool/ i64/ str/ value/ is_enum("k")`；**secret 不进快照**，用 `ctx.secret("k")`。
- 插件私有持久化：`ctx.data_set("prefix/key", &value)` / `ctx.data_get::<T>("prefix/key")`；键不能为空、≤256 字节、不含 NUL，建议带 `前缀/` 以便 `data_list` 批量取。

## 依赖声明（C3，务必遵守）

- **插件不能枚举宿主已装插件**（C3 硬约束）。
- 需要别的插件只在 `manifest.plugin_dependencies: Vec<PluginDependency{plugin_id, requirement: Required|Optional}>` 声明。
- 宿主统一解析：`Required` 缺失 → 本插件不可用、Action 移除、启动不中断；`Optional` 缺失 → 仍可用；传递失效会连带禁用。
- 自依赖 → `InvalidManifest`；环允许。插件上下文不提供任何 catalog API（无法枚举/读取其它插件）。

## 自查清单（提交前逐条过）

- [ ] ActionId 以 `<plugin_id>.` 开头（否则 `NamespaceViolation`）。
- [ ] `author` 非空；`actions()` 至少 1 个（否则 `NoActions`）。
- [ ] 无自依赖、无重复 `plugin_dependencies`、setting key/surface id 不重复。
- [ ] 没有在 `search_providers()` / `manifest()` / 构造函数里做 I/O 或起后台任务（放 `activate`）。
- [ ] 没有枚举/读取其它插件（C3）。
- [ ] Provider 的每个 `SearchResult` 都有 `target`。
- [ ] `file_extensions` 小写、不带点。
- [ ] 用 `ctx.theme()` 而不是自己缓存主题；`on_event` / `on_event_reply` 只实现一个。
- [ ] 插件不自己维护 Surface 返回栈；`data_*` 的 `Unavailable` 已降级处理。
- [ ] `OpenSurface` 只带 `surface_id` + `params`；目标 Surface 有 `render`；导航带 `plugin_id`。
- [ ] 长任务检查 `ctx.cancellation` 并在取消时返回 `ActionError::Cancelled`。
- [ ] 用 `ctx.platform()` 调用平台能力；未注入时降级，没有自己拼 OS 命令。
- [ ] 没有实现占位的 `Plugin::ui()`。
- [ ] `native = true` 时已导出 `native_factories()`。
- [ ] 新增 struct/field/fn 有中文注释；日志/异常用英文。
- [ ] 改过 `plugins.toml` 已跑 `cargo xtask plugins sync`；未手改 `plugin-bridges/`。
- [ ] `cargo check --workspace --all-targets` 零 warning；相关 crate 测试通过。

## 常见失败对照

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| `NamespaceViolation` | 动作 id 没加 `<plugin_id>.` 前缀 | 改 id |
| `NoActions` | `actions()` 返回空 | 至少给一个 Action |
| `InvalidManifest` | 空 id/author、自依赖、重复依赖 | 按提示修正 |
| `DuplicateSettingKey` / `SurfaceIdCollision` | 同插件内 key/id 重复 | 去重 |
| 外部插件没生效 | 忘了 `cargo xtask plugins sync` | 重跑 sync |
| 插件未出现在列表 | `enabled=false` 或 `plugins=[…]` 类型名错 | 检查配置 |
| 搜索卡顿 | Provider/构造函数里做了 I/O | 移到 `activate` 或缓存 |
| 主题不跟随 | 插件缓存了主题 | 每次调用期读 `ctx.theme()` |
| `data_*` 返回 `Unavailable` | 宿主没注入存储（headless/测试） | 降级为「不持久化」，不要当致命错误 |
| 原生 Surface 跨 IPC 空白 | 原生视图只支持进程内 | 跨进程只能传 `ActionOutcome` 数据 |
| 打开 Surface 弹「页面不可用」 | 工厂没注册到 `NativeSurfaceRegistry` | 检查 `(plugin_id, surface_id)` 是否一致 |
| `OpenSurface` 传 `content` 编译失败 | 已收窄为纯跳转请求 | 只传 `surface_id` + `params` |
| 导航找错 Surface | `surface_id` 只在插件内唯一 | `host.navigate` 必须带 `plugin_id` |

## 参考实现

`crates/flick-builtins/src/` 下：`symbol/mod.rs`（Emoji/符号：search_invocable）、`apps.rs`（search_invocable+execution_event+附件）、`web_search/`（常驻 SearchProvider + NeedsInput + 内部 Action）、`ocr.rs`（Capability+ClipboardImage）、`probe.rs`（能力调用探针）。原生工厂：`crates/flick-builtins-gui/src/symbol.rs`。外部示例：`plugins/flick-plugin-host_info/`（原生 GPUI Surface + `native_factories()` + 提供 `com.flick.host_info.system_report` 能力）。
