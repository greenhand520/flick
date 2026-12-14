# Flick 插件开发指南

> 本文档面向**开发者与 AI Agent**，说明如何为 Flick 开发插件，涵盖两种形态：
>
> 1. **内置插件**（`crates/flick-builtins`，随仓库编译）；
> 2. **外部 Rust 插件**（独立仓库，通过 `plugins/plugins.toml` + 桥接 crate 接入）。
>
> 阅读顺序建议：先看第 1–3 节建立模型，再照第 4/5 节的模板动手，最后查第 6 节 API 参考。

---

## 1. 插件模型总览

一个插件就是实现了 `flick_plugin::Plugin` 的一个 Rust 类型。它提供：

| 组成 | 由谁提供 | 说明 |
| --- | --- | --- |
| **manifest**（元数据） | `Plugin::manifest()` | id、名称、作者、版本、分类、设置声明、Surface 声明、依赖等 |
| **actions**（动作集） | `Plugin::actions()` | 至少 1 个；每个动作 = 描述符 + 执行体 |
| **lifecycle**（可选） | `Plugin::lifecycle()` | `activate` / `deactivate` / `idle_timeout`，启动时统一激活 |
| **search providers**（可选） | `Plugin::search_providers()` | 每次查询动态返回候选行 |
| **surfaces**（可选） | `Plugin::surface_handler()` / `surface_handlers()` | 数据驱动的面板/弹层 UI；可返回导航请求。原生 GPUI 视图的工厂不在这层，内置的放 `flick-builtins-gui`、外部的放插件桥接层 |
| **capabilities**（可选） | `Plugin::capabilities()` | 供宿主或其它插件调用的稳定能力 |

调用期还能从 `PluginContext` 拿到宿主注入的东西：**协作式取消句柄**（`ctx.cancellation`）、**当前主题**（`ctx.theme()`）和**插件私有键值存储**（`ctx.data_get/set/delete/list/clear`）。主题与存储在每次调用前由宿主刷新，插件不需要订阅事件。进程外插件拿到的仍是同一批句柄——
存储与设置走 IPC 代理，宿主那边怎么落盘插件看不到也管不着（见 6.6.2、6.8）。

运行时把插件注册进 `ActionRuntime`（内部 `ActionRegistry`），随后：

- **搜索**：`route_input` / `search_invoke` 汇总各动作与各 Provider 的候选；
- **执行**：用户选中后 `invoke` 调用 `ActionHandler::invoke`；
- **执行结果行**：`search_invocable` 动作返回 `ActionOutcome::Data` 会被归一化为可点击的执行项，用户点击时走 `ActionHandler::execution_event`；
- **Surface**：动作返回 `ActionOutcome::OpenSurface { surface_id, params }`（**纯跳转请求，不带内容**）；运行时按 `(plugin_id, surface_id)` 查原生工厂并创建会话，窗口内容由插件自己的 GPUI 视图画。导航请求由视图里的 `navigate()` 发出，返回栈由宿主维护。

```
用户输入 ─▶ InputContext ─▶ route_input/search_invoke ─▶ RouteItem 列表 ─▶ 选中
                                                                          │
                     ┌────────────────────────────────────────────────────┘
                     ▼
        Action ─▶ ActionHandler::invoke(req, ctx) ─▶ ActionOutcome
                     │                                   ├─ Data / Text / Notice / Url / File
                     │                                   ├─ NeedsInput  (进入搜索模式收集参数)
                     │                                   ├─ OpenSurface (运行时渲染目标 Surface)
                     │                                   └─ Error(ActionError)
                     └─ 执行项点击 ─▶ ActionHandler::execution_event(..., input, ctx)
```

### 关键约束（务必遵守）

- **必须声明至少 1 个 Action**，否则注册报 `PluginRegistrationError::NoActions`。
- **ActionId 必须以 `<plugin_id>.` 为前缀**（命名空间校验），例如插件 `flick.builtin.symbol` 的动作 `flick.builtin.symbol.emoji`。
- **插件 id 规则**：非空、不等于 `core`，首字符为 ASCII 字母/数字，其余只允许 ASCII 字母/数字、`.`、`_`、`-`。
- **作者必填**（`manifest.author` 不能为空）。
- **同一插件内** `settings[].key` 与 `surfaces[].id` 各自不得重复；`plugin_dependencies` 不得重复、不得依赖自身。
- **Surface id 只在所属插件内唯一**（跨插件可重名）。打开或导航 Surface 时必须同时给出 `plugin_id` 与 `surface_id`，宿主按 `(plugin_id, surface_id)` 精确解析。
- **C3 隔离**：插件**不能**获取宿主已安装的插件列表，插件上下文不提供任何 catalog API。需要别的插件时只能在 `manifest.plugin_dependencies` 里声明，由宿主检查。
- **慢初始化不要放在 `search_providers()` / `manifest()` / 构造函数**：注册期持写锁，会拖慢启动。一次性初始化放 `PluginLifecycle::activate`。
- **日志/异常信息用英文**，用户可见文案可用中文。
- 所有新增的 struct / field / fn 建议补中文注释（与仓库风格一致）。

---

## 2. 插件形态一：内置插件

内置插件位于 `crates/flick-builtins/src/`，在 `register_builtin` 中注册：

```rust
// crates/flick-builtins/src/lib.rs
pub async fn register_builtin(runtime: &ActionRuntime) -> Result<(), PluginRegistrationError> {
    runtime.register_plugin(&AppsPlugin::default()).await?;
    runtime.register_plugin(&SymbolPlugin).await?;
    runtime.register_plugin(&PluginPagePlugin).await?;
    runtime.register_plugin(&WebSearchPlugin).await?;
    runtime.register_plugin(&OcrPlugin).await?;
    // 全部注册完成后统一解析依赖，结果与注册顺序无关。
    for error in runtime.resolve_dependencies().await {
        tracing::warn!(?error, "plugin dependency unresolved");
    }
    Ok(())
}
```

内置插件只依赖 `flick-runtime`（它 re-export 了 `flick-plugin` 的全部契约类型）：

```rust
use flick_runtime::{ActionHandler, ActionSpec, Plugin};
```

> **关于 `flick-builtins-gui`**：内置插件的**动作与数据驱动 Surface** 都在 `flick-builtins`（不依赖 gpui/wgpu）；只有**原生 GPUI 视图工厂**放在 `crates/flick-builtins-gui`，由 `flick-builtins-gui::register_native(&mut NativeSurfaceRegistry)` 在宿主启动时注入。这样 `flick-runtime` / `flick-builtins` 的测试与 headless 场景不必编译整套图形栈。

新增一个内置插件的最小步骤：

1. 在 `crates/flick-builtins/src/` 新建 `my_plugin.rs`；
2. 实现 `ActionHandler`、`Plugin`；
3. 在 `crates/flick-builtins/src/lib.rs` 加 `pub mod my_plugin;` 并在 `register_builtin` 里 `runtime.register_plugin(&MyPlugin).await?;`；
4. 若需要原生视图，在 `crates/flick-builtins-gui/src/` 增加工厂并在 `register_native` 注册；
5. `cargo test -p flick-builtins` + `cargo check --workspace --all-targets`。

### 完整最小示例（可直接改名为你的插件）

```rust
use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, Category,
    ConcurrencyPolicy, InputType, PluginContext, PluginKind, PluginManifest, PluginProfile,
    SettingDecl, SettingKind, SettingValue,
};
use flick_runtime::{ActionHandler, ActionSpec, Plugin};

pub const MY_ACTION_ID: &str = "flick.builtin.my.v1.run";

pub struct MyHandler;

#[async_trait::async_trait]
impl ActionHandler for MyHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        if request.input.kind != InputType::PlainText {
            return Err(ActionError::InvalidInput { message: "only plain-text input".into() });
        }
        // 读取本插件命名空间下的设置（见第 6.8 节）
        let greeting = ctx.settings().str("greeting").unwrap_or("hi");
        Ok(ActionOutcome::Text(format!("{greeting}, {}", request.input.text)))
    }
}

pub fn descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(MY_ACTION_ID),
        "My Action",
        vec!["my".into(), "示例".into()],
        ConcurrencyPolicy::Parallel,
    )
}

pub struct MyPlugin;

impl Plugin for MyPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.builtin.my".into(),
            name: "My Plugin".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["my".into()],
            profile: PluginProfile {
                description: "示例插件".into(),
                categories: vec![Category::Developer],
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![SettingDecl {
                key: "greeting".into(),
                renamed_from: None,
                label: "问候语".into(),
                description: "回显前拼接的文本".into(),
                kind: SettingKind::String,
                default: Some(SettingValue::String("hi".into())),
                secret: false,
                unit: None,
            }],
            surfaces: vec![],
            supported_os: vec![],           // 空 = 全部平台
            supported_architectures: vec![], // 空 = 全部架构
            needs_search: false,
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec { descriptor: descriptor(), handler: Arc::new(MyHandler) }]
    }
}
```

---

## 3. 插件形态二：外部 Rust 插件（`plugins/plugins.toml`）

外部插件是**独立 git 仓库 / 独立 workspace**，不能直接作为本仓库的 workspace 成员（否则报 wrong workspace）。因此 Flick 用一层极薄的**桥接 crate** 以路径依赖方式把它编进来。

### 3.1 目录结构约定

```
plugins/
└── flick-plugin-clipboard/              # 插件仓库（git clone 到此处）
    ├── Cargo.toml                       # 插件仓库根（可有自己的 workspace）
    └── crates/
        └── flick-plugin-clipboard/
            ├── Cargo.toml               # 插件 crate
            ├── src/lib.rs               # 实现 Plugin 的类型
            └── src/main.rs              # （可选）进程外插件的入口
```

进程外插件还要一个可执行文件。装载目录形如：

```
<config>/plugins/sub_process/<plugin-id>/
├── <plugin-id>                          # 插件进程可执行文件（与目录同名）
└── manifest.toml                        # 插件清单（含 startup）
```

**目录名就是插件 id**：宿主启动时扫 `<config>/plugins/sub_process/`，每个子目录
当做一个已安装插件，读目录里的 `manifest.toml` 注册，目录名与清单里的 `id`
不一致时以目录名为准。装好之后不必改任何配置文件——把目录复制进去，重启宿主
即可；删掉目录就是卸载。清单里的 `kind` 必须是 `SubProcess` 或 `ExtProcess`，
`startup = "Eager"` 的会在启动时立刻拉起。

不装进宿主也能调：插件仓库自带 `plugin-open`，它自己拉起插件进程、走同一份 IPC
握手、把开窗请求送过去，不经过守护进程。

```bash
cargo run -p flick-plugin-dev --bin plugin-open -- \
  flick.builtin.symbol.emoji emoji --binary target/debug/flick-plugin-emoji
```

搜索框与底栏不用在命令行指定：插件在 `Hello` 里已经把每个 Surface 的
`NativeSurfaceMeta` 报过来了（`needs_search`、`footer` 都在里面），调用方照它说的
做即可。清单文件同理——它是 `PluginManifest` 的反序列化目标，字段以
`flick_plugin/crates/flick-plugin/src/plugin.rs` 为准；注意 `[profile]` 这类表要写在
文件末尾，否则后面的顶层键会落进表里。

`<config>` 在 Linux 上是 `~/.config/flick`（遵守 `XDG_CONFIG_HOME`）。

生成的桥接 crate 位于 `plugin-bridges/`（**不要手改**）：

```
plugin-bridges/
├── flick-plugin-bridge-<name>/          # 每个插件一个桥接 crate
│   ├── Cargo.toml                       # 路径依赖到插件 crate + flick-plugin
│   └── src/lib.rs                       # pub fn plugins() -> Vec<Arc<dyn Plugin>>
└── flick-plugin-register/               # 聚合入口（被 daemon 依赖）
    ├── Cargo.toml
    └── src/lib.rs                       # pub async fn register_all(&ActionRuntime) -> Vec<PluginManifest>
```

### 3.2 `plugins/plugins.toml` 字段

```toml
[plugin.flick-plugin-clipboard]        # 表名 = 插件名
    path = "plugins/flick-plugin-clipboard"          # 插件仓库相对/绝对路径
    crate_dir = "crates/flick-plugin-clipboard"      # 插件 crate 在仓库内的相对路径（留空自动探测）
    plugins = ["ClipboardPlugin"]                    # 插件 crate 里实现 Plugin 的类型名
    url = "https://github.com/greenhand520/flick-plugin-clipboard.git"  # 缺失则不自动克隆
    branch = "main"                                  # 跟随分支（未配置 rev 时生效；缺省用远端默认分支）
    rev = "1b81921c6b739ef2cd9c51ff7eb3fdcdd98688d3" # 固定 commit / tag；配置后忽略 branch
    enabled = true                                   # 仅 enabled 才生成桥接 crate
    # native = false                                 # 若插件导出原生 GPUI Surface 工厂则设 true
```

| 字段 | 必填 | 含义 |
| --- | --- | --- |
| `path` | 是 | 插件仓库路径；不存在且给了 `url` 时会自动 clone |
| `crate_dir` | 否 | 插件 crate 目录（相对插件仓库）；不填则自动探测根目录或一层子目录的 `Cargo.toml` |
| `plugins` | 否 | 要实例化的 `Plugin` 类型名列表（如 `["ClipboardPlugin"]`）；空 = 该插件不导出可注册插件 |
| `url` / `rev` / `branch` | 否 | 同步用的仓库地址与版本；`rev`（commit/tag）优先，其次 `branch`，都缺省用远端默认分支 |
| `enabled` | 否 | 默认 `true`；`false` 时不生成桥接 |
| `native` | 否 | 默认 `false`；插件需导出 `native_factories()`（原生 GPUI Surface）时设 `true` |

### 3.3 外部插件 crate 的 `Cargo.toml`

```toml
[package]
name = "flick-plugin-clipboard"
version = "0.1.0"
edition = "2021"

[dependencies]
async-trait = "0.1"
# 发布/独立仓库用 git 依赖；在本仓库内联开发时也可用 path 依赖
flick-plugin = { git = "https://github.com/greenhand520/flick.git", branch = "main" }
serde_json = "1"
```

> **只依赖 `flick-plugin` 就够了，不要引入 `flick-domain`。** 后者是宿主内部
> crate（搜索路由、主页快照、设置 schema、使用记录），它反过来依赖
> `flick-plugin`，插件引它只会把一大堆用不上的宿主类型拉进依赖树。
>
> `flick-plugin` 是**纯契约层，不依赖 tokio**；取消通过 `ctx.cancellation`（`Cancellation` trait）暴露，插件不需要引入 `tokio-util`。

### 3.4 外部插件 `src/lib.rs`（最小骨架）

```rust
use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ConcurrencyPolicy,
    PluginContext, PluginKind, PluginManifest, PluginProfile,
};
use flick_plugin::{ActionHandler, ActionSpec, Plugin};

pub const PLUGIN_ID: &str = "flick.plugin.clipboard";
pub const HISTORY_ACTION_ID: &str = "flick.plugin.clipboard.v1.history";

pub struct ClipboardHistoryHandler;

#[async_trait::async_trait]
impl ActionHandler for ClipboardHistoryHandler {
    async fn invoke(&self, _request: ActionRequest, _ctx: PluginContext)
        -> Result<ActionOutcome, ActionError>
    {
        Ok(ActionOutcome::Notice { message: "剪贴板历史插件已加载".into() })
    }
}

pub struct ClipboardPlugin;

impl Plugin for ClipboardPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: PLUGIN_ID.into(),
            name: "剪贴板历史".into(),
            author: "greenhand520".into(),
            version: "0.1.0".into(),
            kind: PluginKind::ExtRust, // 外部 Rust 插件用 ExtRust
            icon: None,
            keywords: vec!["clipboard".into()],
            profile: PluginProfile { description: "记录并搜索剪贴板历史".into(), ..Default::default() },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            surfaces: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            needs_search: false,
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }
    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::from_static(HISTORY_ACTION_ID),
                "剪贴板历史",
                vec!["clipboard".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(ClipboardHistoryHandler),
        }]
    }
}
```

### 3.5 接入步骤

```bash
# 1) 把插件仓库放到 plugins/<name>（或用 url 让它自动 clone）
# 2) 在 plugins/plugins.toml 增加 [plugin.<name>] 段
# 3) 生成 / 更新桥接 crate + 聚合入口
cargo xtask plugins sync
# 4) 编译、运行
cargo build -p flick-daemon
# 5) 跑该插件的测试
cargo xtask plugins test
# 6) CI 一致性校验（生成结果是否与配置一致）
cargo xtask plugins --check
```

`cargo xtask plugins sync` 会重写：

- `plugin-bridges/flick-plugin-bridge-<name>/`（新插件）；
- `plugin-bridges/flick-plugin-register/src/lib.rs` 的 `// BEGIN GENERATED … // END GENERATED` 区间，把每个桥接 crate 的 `plugins()` 注册进运行时，返回成功数量。

daemon 启动时调用：

```rust
// crates/flick-daemon/src/main.rs
let external = flick_plugin_register::register_all(&runtime).await; // 注册全部外部插件
```

> `plugin-bridges/` 是生成产物，**不要手改**；改配置后重跑 `cargo xtask plugins sync`。

---

## 4. 插件形态三：进程外插件（独立进程）

插件可以是**独立进程**：自己跑 gpui、开自己的窗口、自己画界面。与本仓库内
`BuiltInRust` 插件的唯一差别是通信方式——那条链路上跑的是 IPC 帧而不是进程内
事件，**共享的是同一份视图代码**。

### 4.1 什么时候选进程外

| 情况 | 建议 |
|---|---|
| 界面固定、不需要跨插件调度 | 进程内（形态一 / 二），启动快、调试简单 |
| 界面复杂、依赖较多、容易 panic | 进程外：崩了只崩自己，宿主照常可用 |
| 需要独立更新节奏 / 独立签名 | 进程外 |

### 4.2 依赖与入口

插件 crate 需要 `flick-plugin-runner`（进程侧装配）与 `flick-plugin-ui`：

```toml
[[bin]]
name = "flick-plugin-emoji"
path = "src/main.rs"

[dependencies]
clap = { version = "4", features = ["derive"] }
flick-plugin-runner = { path = ".../crates/flick-plugin-runner" }
flick-plugin-ui = { path = ".../crates/flick-plugin-ui" }
tokio = { version = "1", features = ["rt-multi-thread", "net", "sync"] }
```

入口就是一次调用——连宿主、自我介绍、起协议线程、开 gpui 主循环都在运行时里：

```rust
fn main() {
    flick_plugin_runner::run(flick_plugin_runner::Plugin {
        id: flick_plugin_emoji::PLUGIN_ID,
        surfaces: flick_plugin_emoji::register_surface,
        actions: flick_plugin_emoji::surface_actions,
    });
}
```

三个字段就是各插件之间全部的差异，其余每一步都由宿主协议规定，不该让每个
插件复述一遍。`surfaces` 收的是**注册函数**而不是注册表实例：注册表不可复制，
填什么由插件决定，填进哪一份由运行时决定（主线程与协议线程各持一份语义上等价
的）。运行时自己用 `Arc` 包一份共享给两边。

签名是 `fn(&mut NativeSurfaceRegistry)` 与 `fn() -> Vec<ActionSpec>`——写成
普通函数项，不必包闭包。

**想在自己初始化与开窗之间插一手**（建连接池、读配置、预热缓存）时用低层
形态，`run` 本来就是这两块的组合：

```rust
fn main() {
    let prepared = flick_plugin_runner::prepare(flick_plugin_runner::Plugin {
        id: PLUGIN_ID,
        surfaces: register_surface,
        actions: surface_actions,
    })
    .expect("连宿主");

    // 到这里宿主已经认下这个进程，可以放心做自己的初始化。
    warm_up_cache();

    prepared.run_gpui();
}
```

两个入口都不返回：gpui 的主循环一进去就不出来，而「窗口还开着却退出了主
循环」在插件进程里没有意义。启动失败会以非零码退出，并在 stderr 上写明原因。

### 4.3 启动策略与握手

清单里的 `startup` 决定宿主何时拉起进程：

| 值 | 含义 |
|---|---|
| `"Lazy"` | **默认**。第一次被调用时才拉起 |
| `"Eager"` | 宿主启动时一并拉起 |

宿主拉起时命令行固定带 `--socket <path>`，随后：

1. 宿主先 `bind` 好 socket，再 `spawn` 子进程，所以插件连上来时监听已就绪；
2. 插件连上后**首帧必须是 `Hello`**，且自报的 `plugin_id` 与目录名一致；
   不一致、超时未连、或插件进程提前退出，宿主都会杀掉进程并记录原因；
3. 宿主回 `Welcome`，此后双向收发。

socket 放在 daemon 的 runtime 目录下，随会话结束收回。

这条握手是**宿主侧与插件侧都必须**兑现的约定，代价不对称：插件漏发 `Hello`
不是「少了点信息」，而是宿主等不到首帧、直接把进程判死。`flick_plugin_runner::run`
已经把首帧交给传输线程，在收帧循环起来之前写出去；只要入门时走它（或
`prepare`），这条就自动兑现。想单独调试这条链路，见
[6.5](#65-不经宿主调试插件进程flick-plugin-open)。

### 4.4 界面里必须遵守的两条

- **`render` 不得阻塞**：它是 gpui 的绘制帧，任何同步等待都会让整个窗口卡住。
  需要等待的事情（网络、磁盘、IPC 回包）要么在后台线程做好再通知，
  要么先画占位再更新。
- **`render` 不得做 IO**：字面意义上的文件读写、socket 收发、进程启动都不要
  放在里面。读一次配置也在启动时读完缓存起来。

这两条对进程内插件同样适用——只是进程外插件卡住自己之后，宿主不会跟着卡。

### 4.5 与进程内插件的关系

两者共用同一份 `Plugin` 契约（`flick-plugin`）、同一份 `SurfaceHost` 契约
（`flick-plugin-protocol`）、同一份窗口词汇与视图实现（`flick-plugin-ui` +
`flick-plugin-ui-gpui`）。换句话说：**「谁画」「排什么命令」是同一个答案，
「谁来执行」才分岔**——进程内是 gpui 回调，进程外是 IPC 帧。

所以把一个插件从进程内改成进程外，改的是装配方式，不是界面代码。

---

## 5. 开发步骤清单（Checklist）

无论内置还是外部，按此顺序推进：

1. **确定插件 id**（如 `flick.plugin.demo`）与动作 id（`<plugin_id>.v1.<name>`）。
2. **实现 `Plugin::manifest()`**：填齐 id/name/author/version/kind/keywords/profile，声明 settings / surfaces / dependencies / capabilities。
3. **实现 `ActionHandler`**：
   - `invoke` 校验 `request.input.kind`，返回合适的 `ActionOutcome`；
   - 需要执行项时把 `descriptor.search_invocable = true`，返回 `ActionOutcome::Data(json 数组)`，并在 `execution_event` 处理 `Activate`；
   - 缺参数时返回 `ActionOutcome::NeedsInput { … }` 让面板收集。
4. **（可选）实现 `PluginLifecycle`**：把扫描目录、建索引等一次性 I/O 放 `activate`。
5. **（可选）实现 `SearchProvider`**：`descriptor()` 返回静态描述，`search()` 按 `InputContext` 返回 `SearchResult`（每行自带 `InvocationTarget`）。
6. **（可选）提供 Surface**：在 `NativeSurfaceRegistry` 里按 `(插件 id, surface id)` 注册元数据与 `NativeSurfaceFactory`；动作返回 `ActionOutcome::open_surface("surface.id")`（纯跳转请求），窗口内容由你的工厂产出的 GPUI 视图画。
7. **（可选）实现能力**：manifest.capabilities 声明 `CapabilityDescriptor`，`capabilities()` 返回 `CapabilitySpec`。
8. **注册**：内置 → `register_builtin`；外部 → `plugins.toml` + `cargo xtask plugins sync`；进程外 → 另加 `src/main.rs` 与清单 `startup = "Eager"`（见第 4 节）。
9. **测试**：`cargo test -p <crate>`；外部 `cargo xtask plugins test`；整体 `cargo check --workspace --all-targets`。
10. **自查约束**：命名空间前缀、author 非空、至少 1 个 Action、无自依赖/重复依赖、无 C3 违规、无慢初始化。

---

## 6. 测试与本地验证

`ActionRuntime` 提供完整测试入口（`crates/flick-runtime`）：

```rust
let runtime = ActionRuntime::new(Arc::new(HostInfo::default()), Arc::new(NoopPaths));
runtime.register_plugin(&MyPlugin).await.unwrap();
runtime.activate_all_plugins().await;

// 路由（模拟一次查询）
let snapshot = SearchInputSnapshot::text("hello".into(), InputSource::Manual);
let ctx_in = InputContext::from_snapshot(QueryGeneration::INITIAL, &snapshot);
let routes = runtime.route_input(&ctx_in).await;

// 直接调用动作
let req = ActionRequest {
    invocation_id: InvocationId::new(),
    action_id: ActionId::from_static(MY_ACTION_ID),
    input: ActionInput::plain_text("hello"),
    source: ActionSource::Ui,
    deadline: Deadline::from_secs(30),
};
let outcome = runtime.invoke(req).await;   // -> flick_domain::InvokeOutcome
// 普通结果：InvokeOutcome::Completed(ActionOutcome)
// 打开 Surface：InvokeOutcome::SurfaceOpened(SurfaceOpen)
```

插件 crate 自己的单元测试通常只需构造 `PluginContext`：

```rust
let ctx = PluginContext::new(
    flick_domain::uncancelable(),            // 测试里用永不取消的句柄
    std::sync::Arc::new(flick_domain::HostInfo::default()),
    flick_domain::settings::ConfigSnapshot::empty(),
    "flick.plugin.demo",
    std::sync::Arc::new(flick_domain::NoopPaths),
);
```

---

## 6.5 不经宿主调试插件进程（`flick plugin-open`）

平时插件由守护进程拉起。调插件时这条便利会挡路：你想验证刚改过的二进制，
守护进程却还挂着上一版；或者你想在插件进程里下断点，却发现它是被守护进程
spawn 出去的，不在你的终端下。

`flick plugin-open` 把 CLI 自己当作宿主：

```bash
flick plugin-open <PLUGIN_ID> <SURFACE_ID> [--binary PATH] [--param k=v] [--needs-search] [--footer]
```

它会自己 bind socket、自己拉起插件、自己发 `HostMessage::OpenWindow`。走的
是与守护进程**同一份** `flick-plugin-ipc`，所以插件侧一行都不用改，也没有
第二套协议。

- `--binary` 缺省按安装约定找 `<配置根>/plugins/sub_process/<id>/<id>`。
- 该子命令在解析守护进程 socket 之前就分流，所以**没跑守护进程也能用**。
- 窗口仍由插件进程自己画；CLI 只负责握手与开窗，并一直挂着直到插件退出。
  反过来，CLI 一退出插件就被收掉（`kill_on_drop`），窗口随之消失——调试时
  别急着按 Ctrl-C。

两个前提值得记住，它们决定了这套调试能不能看到效果：

1. **首帧必须是 `Hello`**。宿主拿它当握手，超时就判启动失败。走
   `flick_plugin_runner::run` 就自动兑现；若你自己拼入口，用
   `PluginRunner::hello()` 构造再交给 `spawn_transport_greeting`，由传输线程
   在收帧循环起来之前写出去。
2. **插件自绘窗口需要图形环境**。在没显示服务的机器（纯 SSH、CI）上，gpui
   初始化会先卡住，连 `Hello` 都发不出来。要验协议本身，改用
   `cargo build -p flick-plugin-ipc --features fake-plugin` 得到的
   `fake-plugin` 当靶子。

---

## 7. API 参考（全量）

> 权威来源：`crates/flick-plugin/src/*.rs`。下面列出插件作者会接触到的全部公共 API。
>
> 契约类型（动作、清单、Surface、主题、设置声明、能力）全部住在
> `flick-plugin`；`flick-domain` 里的同名转出只是宿主内部为了少改 import 而留的
> 通道，插件不该依赖它。

### 6.1 `Plugin` trait（`flick-plugin`，位于 `contract.rs`）

```rust
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;
    fn actions(&self) -> Vec<ActionSpec>;

    // 以下均带默认实现，按需覆盖
    fn lifecycle(&self) -> Option<Arc<dyn PluginLifecycle>> { None }
    fn ui(&self) -> Option<&dyn PluginUiFactory> { None }          // 占位 trait（签名稳定）
    fn capabilities(&self) -> Vec<CapabilitySpec> { Vec::new() }
}
```

> **`Plugin` 刻意没有 `search_providers()`。** 动态搜索来源走宿主侧的
> `SearchProviderPlugin` 扩展 trait——它的签名带 `InputContext` 与 `SearchResult`，
> 那是宿主内部的输入解析与搜索聚合模型，放不进契约层。
> 注册时用 `register_plugin_with_search` 而不是 `register_plugin`。

### 6.2 `ActionHandler` trait

```rust
#[async_trait]
pub trait ActionHandler: Send + Sync {
    async fn invoke(
        &self,
        request: ActionRequest,
        ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError>;

    /// 用户对 Execution 项的操作；默认 no-op。
    async fn execution_event(
        &self,
        parent_action_id: &ActionId,
        item_id: &str,
        event: ExecutionEventKind,
        input: &ActionInput,     // 产生该条目的那次查询的输入（可能带文件/图片）
        ctx: PluginContext,
    ) -> Result<Option<ActionOutcome>, ActionError> { Ok(None) }
}
```

> 运行时用 `tokio::select!` 让处理器与 deadline / 外部取消竞速；长任务应轮询 `ctx.cancellation.is_cancelled()`（或 `ctx.cancellation.cancelled().await`），见 6.6.3。

### 6.3 `ActionSpec` / `ActionDescriptor`

```rust
pub struct ActionSpec {
    pub descriptor: ActionDescriptor,
    pub handler: Arc<dyn ActionHandler>,
}

pub struct ActionDescriptor {
    pub id: ActionId,
    pub version: String,                    // 默认 "1.0.0"
    pub title: String,
    pub keywords: Vec<String>,              // 纯文本搜索召回关键词
    pub concurrency: ConcurrencyPolicy,     // Parallel | Exclusive
    pub search_invocable: bool,             // true：可被搜索阶段调用，Data 归一化为执行项
    pub input_matchers: Vec<InputMatcher>,  // 接受的输入入口；空 = 不接受任何输入
    pub visibility: ActionVisibility,       // Public | Internal
    pub permissions: Vec<String>,           // 动作额外权限（与插件权限合并去重）
}

impl ActionDescriptor {
    pub fn new(id: ActionId, title: impl Into<String>,
               keywords: Vec<String>, concurrency: ConcurrencyPolicy) -> Self;
    pub fn effective_permissions(&self, plugin_permissions: &[String]) -> Vec<String>;
}
```

#### 6.3.1 输入匹配指令 `input_matchers`（对齐 uTools「匹配指令」）

`input_matchers` 声明动作**接受哪些输入**，取代了旧的 `supported_inputs` / `file_extensions`。
每个 matcher 带一个 `label`，**命中时作为结果标题展示**。

- **空列表 = 不接受任何输入**。动作在搜索阶段会收到空输入（搜索框文本不传入）。
- 命中入口决定结果分组：首词命中 `keywords` 的归「关键词结果组」，命中 `input_matchers` 的归「搜索结果组」。
- 按声明顺序取**第一个**命中的 matcher。

五种 matcher（`serde(tag = "type", rename_all = "snake_case")`）：

| `type` | 字段 | 说明 |
|---|---|---|
| `over` | `label`, `exclude?`, `min_length?`, `max_length?` | 任意文本；普通纯文本动作用它 |
| `regex` | `label`, `pattern?`, `min_length?`, `max_length?` | 正则匹配文本；`pattern` 为空或「万能正则」视为永不命中 |
| `img` | `label` | 剪贴板/粘贴图片 |
| `files` | `label`, `file_type?`(`file`/`directory`), `extensions?`, `match?`, `min_length?`, `max_length?` | 文件/文件夹；`extensions` 与 `match`（文件名正则）最多配一个 |
| `window` | `label`, `app?`, `title?` | 匹配活动窗口（本轮仅占位，恒不命中） |

JSON（`plugin.json` 中的动作声明）示例：

```json
{
  "input_matchers": [
    { "type": "over", "label": "计算" },
    { "type": "regex", "label": "打开 URL", "pattern": "^https?://" },
    { "type": "img", "label": "识别图片文字" },
    { "type": "files", "label": "Rust 文件", "file_type": "file", "extensions": ["rs"] }
  ]
}
```

> 注册表在 `search_invoke` 阶段用每个描述符的 `input_matchers` 过滤候选：只有真正接受该输入的动作才会被执行，避免把图片等不兼容输入喂给仅文本动作。

### 6.4 `ActionRequest` / `ActionInput` / `InputType`

```rust
pub struct ActionRequest {
    pub invocation_id: InvocationId,
    pub action_id: ActionId,
    pub input: ActionInput,
    pub source: ActionSource,   // Ui | SearchRoute | Cli | Plugin | SystemEvent | Mcp
    pub deadline: Deadline,     // Deadline::from_secs(n)
}

pub struct ActionInput {
    pub kind: InputType,
    pub text: String,
    pub image: Option<ImageData>,     // kind == ClipboardImage 时
    pub files: Vec<FileInput>,        // 多文件/文件夹；text 仍是首个 file:// URI
}
// 便捷构造：ActionInput::plain_text(s) / clipboard_image(mime, bytes) / none()

pub struct ImageData { pub mime: String, pub bytes: Vec<u8> }

pub struct FileInput {
    pub uri: String,               // file:// URI
    pub display_name: String,
    pub extension: Option<String>, // 小写、不带点
    pub is_dir: bool,
    pub mime: Option<String>,
}

pub enum InputType {
    PlainText, Url, PathCandidate, MathExpression,
    File, Files, ClipboardImage, None,
}
```

`InputContext`（Provider 的入参，`crates/flick-domain/src/input.rs`——动态搜索来源仍在宿主侧）：

```rust
pub struct InputContext {
    pub generation: QueryGeneration, // 用于丢弃过期结果
    pub raw_text: String,
    pub source: InputSource,         // Manual | Paste | DragDrop | ClipboardRecent
    pub facets: Vec<InputFacet>,     // 文本/URL/路径/数学等的并存解释证据
}
// InputContext::from_snapshot(generation, &SearchInputSnapshot)
```

### 6.5 `ActionOutcome`（全变体）

```rust
pub enum ActionOutcome {
    Data(serde_json::Value),
    Notice { message: String },
    Error(ActionError),
    Text(String),
    Url(String),
    File(FileRef),
    NeedsInput { field: String, label: String, placeholder: String, prefill: String },
    /// 纯跳转请求：内容由目标 Surface 的处理器渲染，动作不再自带内容。
    OpenSurface {
        /// 目标 Surface id（在所属插件内唯一）。
        surface_id: String,
        /// 打开参数（如插件页的 `plugin_id`）。
        params: BTreeMap<String, String>,
    },
}
// 便捷构造：
//   ActionOutcome::open_surface("surface.id")
//   ActionOutcome::open_surface_with_params("surface.id", params)
```

> **`OpenSurface` 只表达「打开哪个 Surface、带什么参数」。** 运行时按 `(动作所属 plugin_id, surface_id)` 查到原生工厂元数据并创建会话；成功后对外返回 `InvokeOutcome::SurfaceOpened(SurfaceOpen { surface_id, session_id, needs_search, plugin_id, params, human_description, from_plugin_id, search_placeholder, geometry, footer })`。若该 `(plugin_id, surface_id)` 没有注册工厂，返回 `ActionError::UnknownSurface { plugin_id, surface_id }`（code `UNKNOWN_SURFACE`）。

> **`NeedsInput` 就是「借搜索输入框补参」的正式契约——不需要自建 Surface。** 动作的 `invoke` 返回 `ActionOutcome::NeedsInput { field, label, placeholder, prefill }` 时，面板进入**搜索模式**：输入框左侧显示 `label`（可配 `plugin_icon`），占位符显示 `placeholder`，并预填 `prefill`。用户在输入框补完并回车后，面板会**用保留的 `fields`（引擎/站点 id 等）+ 新文本重新调用同一个动作**，动作再根据 `field` 是否已填决定继续或产出结果。
> - 典型用法（网页收藏的搜索引擎）：动作首次被调用时引擎已定、查询为空 → 返回 `NeedsInput`；用户在搜索框里打出搜索词回车 → 动作带齐 `engine` + `query` 再次被调用 → 直接 `Url` 打开浏览器。
> - 约束：`NeedsInput` 的 `field` 必须与 `InputSchema` 中该字段名一致；`label` 会作为作用域提示常驻显示；不要用它做「结果页」，它是**模态补参**，补完即退出搜索模式。
> - 面板**永不自动执行**结果：无论召回几条，都需要用户按回车或点击才触发（对齐 uTools）。因此返回 `NeedsInput` 的动作不会被"猜着自动执行"，用户补参后回车才会推进。

#### 6.5.1 回车执行、结果分组与受管关键词

**搜索结果永不自动执行。** 按回车执行当前选中项；用户未手动上下移动过时，默认执行**第一段（关键词命中段）的第一条**（无关键词命中则为匹配段第一条）。结果在前端按**每条结果自身的展示视图**（`SearchSource.view`，普通动作视为 Grid）分三段纵向排列，**只看视图、不看来源**，保证 Grid 永远在上、List 永远在下、绝不混行：

- **关键词命中段（Grid）**：首词命中该动作/引擎关键词（`trigger_matches`，含拼音/首字母）的结果（`group_kind == Keyword`）；
- **匹配结果段（Grid）**：其余 Grid 视图结果；Provider 结果按 provider `title` 分小节；
- **列表段（List）**：所有 `List` 视图结果，**不论来源**，按标题分小节置于最后。

**受管关键词（每动作 1–3 个）。** 动作描述符 `ActionDescriptor.keywords` 即其关键词集合，约束 `KEYWORDS_MIN = 1`、`KEYWORDS_MAX = 3`（`flick_domain::{KEYWORDS_MIN, KEYWORDS_MAX, normalize_keywords}`）：

```rust
/// 去空白、去重（保序）后校验个数 ∈ [1, 3]。
pub fn normalize_keywords(raw: &[String]) -> Result<Vec<String>, KeywordError>;
```

- 网页收藏的每个搜索引擎是一个「虚拟功能项」，其关键词存为 `Engine.keywords`（1–3 个，可从设置 JSON 覆盖），输入首词命中即剥离该词、余下作为搜索词（`谷歌搜索 rust` → 搜 `rust`；`goo` → 空，进入补参搜索模式）。

**`SearchResult.group_kind`。** 每条结果标注属于哪个组，决定分组与回车优先顺序：

```rust
pub enum ResultGroupKind { Keyword, InputType } // 默认 InputType
pub struct SearchResult { /* …既有字段… */ pub group_kind: ResultGroupKind }
```

> 说明：关键词组判定走首词 `trigger_matches`（严格），不用标题/描述的模糊包含，避免普通词命中标题被误归关键词组。

### 6.6 `PluginContext`（调用期上下文）

```rust
pub struct PluginContext {
    pub cancellation: Arc<dyn Cancellation>,   // 协作式取消，见 6.6.3
    pub settings: ConfigSnapshot,
    pub plugin_id: String,
    pub secrets: Option<Arc<dyn SettingSecretReader>>,
    pub paths: Arc<dyn PluginPaths>,
    // 私有字段，由宿主注入，只能通过下面的方法读取
    // theme: ThemeMode                 当前主题（宿主每次调用前刷新）
    // data:  Option<Arc<dyn PluginDataStore>>  插件私有键值存储
    // platform: Option<Arc<dyn PluginPlatform>> 平台能力（含宿主信息），见 6.6.4
}

impl PluginContext {
    pub fn new(cancellation, settings: ConfigSnapshot,
               plugin_id: impl Into<String>, paths: Arc<dyn PluginPaths>) -> Self;
    pub fn with_secrets(self, secrets: Option<Arc<dyn SettingSecretReader>>) -> Self;
    pub fn with_theme(self, theme: ThemeMode) -> Self;
    pub fn with_data(self, data: Arc<dyn PluginDataStore>) -> Self;
    pub fn with_platform(self, platform: Option<Arc<dyn PluginPlatform>>) -> Self;
    pub fn settings(&self) -> &ConfigSnapshot;
    pub fn plugin_id(&self) -> &str;
    pub fn secret(&self, key: &str) -> Option<String>;
    pub fn theme(&self) -> ThemeMode;            // 当前主题，见 6.6.1
    pub fn platform(&self) -> Option<&dyn PluginPlatform>;  // 平台能力，见 6.6.4
    pub fn data_dir(&self) -> Option<PathBuf>;   // 持久数据目录
    pub fn cache_dir(&self) -> Option<PathBuf>;  // 缓存目录
    pub fn tmp_dir(&self) -> Option<PathBuf>;    // 临时目录
    // 插件私有键值存储，见 6.6.2
    pub fn data_get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, PluginDataError>;
    pub fn data_set<T: Serialize>(&self, key: &str, value: &T) -> Result<(), PluginDataError>;
    pub fn data_delete(&self, key: &str) -> Result<bool, PluginDataError>;
    pub fn data_list(&self, prefix: &str) -> Result<Vec<(String, serde_json::Value)>, PluginDataError>;
    pub fn data_clear(&self) -> Result<usize, PluginDataError>;
}
```

#### 6.6.1 `ctx.theme()`：跟随宿主主题

`ThemeMode` 只有两个值：`Dark` / `Light`。宿主在**每次** `invoke` / `execution_event` / `surface_event` 之前把当前主题写进 `PluginContext`，所以插件不需要订阅任何事件，只要在调用期读一次：

```rust
async fn invoke(&self, request: ActionRequest, ctx: PluginContext)
    -> Result<ActionOutcome, ActionError>
{
    // 输出随主题变化的颜色时，用它而不是自己存一份状态
    let accent = match ctx.theme() {
        ThemeMode::Dark => "#8ab4f8",
        ThemeMode::Light => "#1a73e8",
    };
    Ok(ActionOutcome::Text(accent.to_string()))
}
```

要点：

- **不要在插件里缓存主题**。主题热更新时宿主只会更新下发的 `PluginContext`，插件自己缓存的旧值不会有人来改。
- 原生视图从 `NativeSurfaceInit.theme_snapshot` 一次性拿到主题取值；颜色自己算，宿主不代劳。
- 原生视图另有更细的入口：`NativeSurfaceInit.theme_snapshot` 与 `NativeSurface::apply_theme` / `apply_theme_snapshot`，见 6.12.2。

#### 6.6.2 `ctx.data_*`：插件私有键值存储

宿主为每个插件提供一份**按 `plugin_id` 命名空间隔离**的键值存储（当前实现是 SQLite）。插件只能读写自己的键，看不到别的插件的键，也不需要自己管理数据库文件。

```rust
#[derive(serde::Serialize, serde::Deserialize)]
struct Counter { runs: u64 }

// 读：不存在返回 Ok(None)；JSON 结构不匹配返回 Err(Decode)
let mut counter = ctx.data_get::<Counter>("stats/counter")?.unwrap_or(Counter { runs: 0 });
counter.runs += 1;
// 写：值会序列化成 JSON 落盘
ctx.data_set("stats/counter", &counter)?;

// 列出某前缀下的所有键值（用于渲染「历史记录」这类列表）
let entries = ctx.data_list("stats/")?;   // Vec<(String, serde_json::Value)>

// 删一个键（返回是否真的删掉了）/ 清空本插件全部键（返回删除条数）
let removed = ctx.data_delete("stats/counter")?;
let cleared = ctx.data_clear()?;
```

键规则（`validate_key`）：

- 不能为空；不能超过 256 字节；不能包含 NUL 字符。违反 → `PluginDataError::InvalidKey`。
- 建议用 `前缀/名称` 的形式（如 `stats/counter`），`data_list` 才能按前缀批量取。
- 值必须是可 JSON 序列化的类型；反序列化失败 → `PluginDataError::Decode`。

错误类型 `PluginDataError`（`flick-plugin/src/plugin_data.rs`）：

| 变体 | 含义 |
| --- | --- |
| `Unavailable` | 宿主没有注入存储（headless / 测试环境）。**插件应把它当成「没有持久化」而不是致命错误** |
| `InvalidKey(String)` | 键不合法 |
| `Backend(String)` | 底层存储报错（磁盘、SQLite 等） |
| `Decode(String)` | JSON 反序列化失败 |

注意：`PluginContext::data_*` 在未注入存储时返回 `Unavailable`，不会 panic。写插件时把 `Unavailable` 降级成「本次运行不持久化」，其余错误再往上报。

`ctx.data_dir()` 仍然是文件系统路径入口；结构化的小数据用 `data_*`，大文件/自定义格式用 `data_dir()` 自己管。

**进程外插件**（`SurfaceHost::data_store()`）拿到的是同一份存储，只是换成一条代理：
每次读写变成一条 `HostCall::PluginData{Get,Set,Delete,List,Clear}` 发给宿主，宿主执行后
把值回填到 `HostMessage::CallResult`。插件看不出差别，`PluginDataStore` 的五个方法签名
完全一样。

存储位置由**宿主**决定，插件无权指定——`OpenWindow` 里没有 `data_dir` 参数，插件也不该
自己挑路径：

| 场景 | 位置 | 后端 |
| --- | --- | --- |
| 正常宿主 | 宿主自己的存储 | SQLite（`SqlitePluginDataStore`） |
| 直连开发（`plugin-open` / `flick --plugin-open`） | `<配置根>/plugins/data/<plugin_id>/<key>.json` | 一键一文件（`flick_plugin_dev::store::JsonStore`） |

两个后端对插件不可见：一个是键一个 SQLite 行、另一个是一个键一个文件，而插件手里只有
`get / set / delete / list / clear`。开发工具的目录结构不保证与宿主一致，插件别去读它。

#### 6.6.3 `ctx.cancellation`：协作式取消

领域层不再暴露 tokio 类型，`PluginContext.cancellation` 是纯契约 trait（`crates/flick-plugin/src/cancellation.rs`）：

```rust
pub trait Cancellation: Send + Sync {
    fn cancel(&self);
    fn is_cancelled(&self) -> bool;
    async fn cancelled();          // 可 await 的取消信号
}
```

运行时在取消时调用 `cancel()`（底层是 tokio 的 CancellationToken 适配器，插件看不到 tokio）。长任务写法：

```rust
loop {
    if ctx.cancellation.is_cancelled() {
        return Err(ActionError::Cancelled);
    }
    // …一次可中断的工作片段…
}
// 或者与工作竞速：
tokio::select! {
    _ = ctx.cancellation.cancelled() => return Err(ActionError::Cancelled),
    v = do_work() => return Ok(v),
}
```

要点：

- **不要自己在插件里创建取消令牌**，也不要把 `Cancellation` 存到插件状态里跨调用复用；它只在本次调用期有效。
- 遇到 `is_cancelled` 为真应尽快返回 `ActionError::Cancelled`，不要继续做 I/O。
- headless/测试场景可用 `flick_domain::uncancelable()` 构造一个永不取消的句柄。

#### 6.6.4 `ctx.platform()`：宿主平台能力

宿主通过 `PluginContext` 注入一份平台能力门面，插件用 `ctx.platform()` 取得：

```rust
pub trait PluginPlatform: Send + Sync {
    fn host_info(&self) -> Arc<HostInfo>;
    fn notify(&self, body: &str) -> bool;
    fn open_url(&self, url: &str) -> Result<(), String>;
}
```

```rust
async fn invoke(&self, _request: ActionRequest, ctx: PluginContext)
    -> Result<ActionOutcome, ActionError>
{
    if let Some(platform) = ctx.platform() {
        let info = platform.host_info();
        platform.notify(&format!("任务完成：{}", info.os));
        platform
            .open_url("https://example.com")
            .map_err(|reason| ActionError::InvalidInput { message: reason })?;
    }
    Ok(ActionOutcome::Text("ok".into()))
}
```

要点：

- `ctx.platform()` 为 `None` 时说明宿主未注入能力（例如单元测试），插件应自行降级，不要 panic。
- 宿主信息通过 `ctx.platform()?.host_info()` 按需读取；返回启动期快照（同一 `Arc`），**不重新采集** OS/IP 信息。`PluginContext` 已无 `host_info` 字段。
- `HostInfo` 由 `flick_plugin::HostInfo` 转出，插件无需直接依赖 `flick-domain`。
- `open_url` 只接受 `http://` / `https://` / `mailto:`，实现位于 `crates/flick-platform/src/url.rs`。
- 插件不应 `#![cfg(target_os)]` 自己拼 OS 命令；跨平台适配由宿主实现统一承担。

### 6.7 `PluginManifest`（元数据，`flick-plugin/src/plugin.rs`）

```rust
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub author: String,                       // 必填、非空
    pub version: String,
    pub kind: PluginKind,                     // BuiltInRust | ExtRust | Wasm
    pub keywords: Vec<String>,
    pub icon: Option<String>,                 // 内联 SVG 或相对可执行文件的图片路径；推荐 SVG，可省略
    pub profile: PluginProfile,
    pub permissions: Vec<String>,             // 仅声明，鉴权由宿主执行
    pub plugin_dependencies: Vec<PluginDependency>,
    pub settings: Vec<SettingDecl>,
    pub supported_os: Vec<OperatingSystem>,   // 空 = 全部平台
    pub supported_architectures: Vec<Architecture>, // 空 = 全部架构
    pub capabilities: Vec<CapabilityDescriptor>,
    pub capability_dependencies: Vec<CapabilityDependency>,
}

pub enum PluginKind { BuiltInRust, ExtRust, Wasm }
pub enum OperatingSystem { Linux, Windows, MacOs, Other }  // serde: "macos"
pub enum Architecture { X86_64, Aarch64, Other }
pub enum Category { System, Apps, Files, Developer, Productivity, Media, Network,
                    Text, Translation, Capture, Window, Security, Other }
pub enum ExecutionMode { Local, Remote, Hybrid }

pub struct PluginProfile {
    pub description: String,
    pub categories: Vec<Category>,
    pub tags: Vec<String>,
    pub languages: Vec<String>,
    pub execution: ExecutionMode,
    pub data_handling: Option<String>,
}

impl PluginManifest {
    pub fn supports_platform(&self, os: OperatingSystem, arch: Architecture) -> bool;
}
```

**Surface 在哪声明：** 不在 manifest 里。Surface 由 `NativeSurfaceMeta` 描述元数据
（标题、形态、位置、尺寸声明、是否需要搜索框、是否要底栏），随
`NativeSurfaceRegistry` 注册时给出，键是 `(plugin_id, surface_id)`。同一个 `surface_id`
在不同插件间可以重名，互不影响。

### 6.8 设置（Settings）

声明在 `manifest.settings`，运行时通过 `PluginContext::settings()` 读取调用入口固定的快照（只含非 secret，已合并默认值）。

```rust
pub struct SettingDecl {
    pub key: String,              // 命名空间内短 key（不得含 '.'、不得以 core 开头）
    pub renamed_from: Option<String>, // 旧 key，注册期据此迁移旧值
    pub label: String,
    pub description: String,
    pub kind: SettingKind,
    pub default: Option<SettingValue>,
    pub secret: bool,             // true：密文存储，绝不进明文表/日志/IPC
    pub unit: Option<String>,
}

pub enum SettingKind {
    Bool,
    Integer { min: i64, max: i64, step: Option<i64> },
    String,
    Enum { variants: Vec<String> },
    Path,          // 值用 file:// URI 字符串
    Json,
    Accelerator,   // 全局快捷键组合，如 Alt+Space
}

pub enum SettingValue { Bool(bool), Integer(i64), String(String),
                        Enum(String), Path(String), Accelerator(String), Json(serde_json::Value) }
```

`ConfigSnapshot` 访问器：

```rust
snapshot.value("k") -> Option<&SettingValue>
snapshot.bool("k")  -> Option<bool>
snapshot.i64("k")   -> Option<i64>
snapshot.str("k")   -> Option<&str>       // String / Enum / Path / Accelerator
snapshot.is_enum("k", "variant") -> bool
snapshot.revision() -> u64
```

> **secret 值不进快照**。需要时用 `ctx.secret("key")`（实时解密，返回值 `Option<String>`）。

#### 进程外插件：设置同样能读写

进程外插件没有宿主的设置服务，但**插件自己的设置 Surface**（用户在那里改本插件
的选项）必须能把选择写回去。这条走 IPC，而不是让插件自己找地方存：

| 调用 | 方向 | 说明 |
|---|---|---|
| `HostCall::PluginSettingsGet { plugin_id }` | 插件 → 宿主 | 读快照（不含 secret）。宿主回 `ConfigSnapshot` 的 JSON。 |
| `HostCall::PluginSettingsSet { plugin_id, key, value }` | 插件 → 宿主 | 写一个值。宿主校验声明与类型后落盘，回新 revision。 |
| `HostCall::PluginSettingsReset { plugin_id, key }` | 插件 → 宿主 | 恢复成声明默认值，回新 revision。 |
| `HostCall::PluginSettingsSecret { plugin_id, key }` | 插件 → 宿主 | 取 secret 明文。 |
| `HostMessage::Settings { snapshot }` | 宿主 → 插件 | 值变了。插件按需重取重绘，不必应答。 |

要点：

- **写入权限在宿主**。落盘、校验（键是否存在、类型对不对、secret 加密）全在
  宿主侧；插件只是替用户递一句话，存哪、怎么存与它无关。
- 动作执行前，插件进程会先取一次快照塞进 `ctx.settings()`，所以动作里读设置与
  进程内插件写法完全一样。
- 设置不该走 `data_store`：那是插件自己的键值数据，用户不会在设置界面里看到它。
- 开发工具（`plugin-open`、`flick --plugin-open`）没有设置服务：读回空快照，
  写入如实失败。插件据此走声明默认值，不要因此判断「用户从没改过」。

### 6.9 依赖（C3）

```rust
pub enum DependencyRequirement { Required, Optional }

pub struct PluginDependency {
    pub plugin_id: String,
    pub requirement: DependencyRequirement,
}

// 诊断结果（仅宿主 / `flick doctor` 可见，插件拿不到）
pub struct DependencyStatus {
    pub plugin_id: String,
    pub requirement: DependencyRequirement,
    pub available: bool,
}
```

规则：

- 声明式：只在 `manifest.plugin_dependencies` 里写，宿主统一解析（注册顺序无关）。
- `Required` 缺失 → 该插件标记不可用、其 Action 从注册表移除；其它插件继续，启动不中断，日志 warn。
- `Optional` 缺失 → 插件仍可用。
- 传递失效：A Required→B、B Required→C（C 缺失）→ B 与 A 都不可用。
- 自依赖 → `InvalidManifest`；环（A→B→A）允许。
- **无法枚举/读取其它插件**（C3）：插件上下文不携带 catalog。

宿主侧 API（插件作者不需要调用，但排查问题时有用）：

```rust
// 全部插件注册完成后统一解析；返回未满足的依赖错误列表（仅 warn，不中断启动）。
let errors = runtime.resolve_dependencies().await;
// 诊断：某插件的依赖状态 / 已注册插件 id（仅宿主与 `flick doctor` 可见）
let status: Vec<DependencyStatus> = runtime.dependency_status("flick.plugin.x").await;
let ids: Vec<String> = runtime.registered_plugin_ids().await;
```

> 解析必须在**全部 `register_plugin` 之后**调用一次（`flick-builtins::register_builtin` 已在末尾做这件事）；解析是幂等的，重复调用不会重复移除动作。
>
> 注册入口分三种：`register_plugin`（没有动态搜索来源）、
> `register_plugin_with_search`（插件实现了 `SearchProviderPlugin`，来源随注册一并收编）、
> `register_plugin_with_providers`（调用方已经拿到来源，显式传入）。

### 6.10 动态搜索 Provider

```rust
// 住在宿主侧（flick-domain/src/provider.rs）：它的签名带 InputContext 与
// SearchResult，都是宿主内部的输入解析与搜索聚合模型，不进契约层。
#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn descriptor(&self) -> &SearchProviderDescriptor;
    async fn search(&self, context: &InputContext) -> Vec<SearchResult>;
}

// 插件通过这个扩展 trait 自报来源（flick-domain/src/provider.rs）。
// flick-plugin 的 Plugin 刻意不声明 search_providers()，理由同上。
pub trait SearchProviderPlugin {
    fn search_providers(&self) -> Vec<Arc<dyn SearchProvider>>;
}

pub struct SearchProviderDescriptor {
    pub id: String,
    pub title: String,
    pub trigger: Option<String>,   // 触发词；None = 参与全部查询
    pub debounce_ms: u32,
    pub max_results: usize,
}
```

返回的每行是一个 `SearchResult`（必须自带 `target`）：

```rust
pub struct SearchResult {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<IconRef>,
    pub score: f64,                          // 越大越靠前
    pub target: InvocationTarget,            // 见下
    pub group: Option<String>,
    pub highlight: Option<SearchHighlight>,
    pub execution: Option<ExecutionItem>,
    pub facet: Option<InputFacetKind>,
}

pub enum InvocationTarget {
    Action { action_id: ActionId, input: ActionInput },
    Surface {
        plugin_id: String,               // 必填：Surface 只在插件内唯一
        surface_id: String,
        params: BTreeMap<String, String>,
    },
}
// 便捷构造：InvocationTarget::action(id) / action_with_input(id, input)
//          / surface(plugin_id, surface_id) / surface_with_params(plugin_id, surface_id, params)
```

> `search_providers()` 返回的实例会被宿主**长期持有**，必须无副作用、稳定；不要在里面做 I/O / 扫描目录 / 起后台任务。

### 6.11 执行项（search_invocable 动作）

`descriptor.search_invocable = true` 的动作在搜索阶段被调用，返回 `ActionOutcome::Data`（JSON 数组，元素形如 `{"id","title","subtitle","icon"}`）后由运行时归一化为执行项。用户点击执行项时回调 `ActionHandler::execution_event`：

```rust
pub enum ExecutionEventKind { Activate }

pub struct ExecutionItem {
    pub item_id: String,               // 条目在父 Action 内的稳定标识
    pub parent_action_id: ActionId,
    pub invocation_id: InvocationId,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub badge: Option<String>,
    pub output: serde_json::Value,     // 结构化数据，仅供父 Action 激活时使用
}
```

`execution_event` 的 `item_id` 对应 Data 元素里的 `id`；`input` 是产生该结果的原始查询输入（可据此拿到附件文件）。参考 `crates/flick-builtins/src/apps.rs`。

### 6.12 Surface（原生自绘）

**Surface 只有一种形态：插件提供原生 GPUI 视图。** 早期的数据驱动节点树
（`SurfaceContent` / `SurfaceNode` / `SurfaceHandler` / `SurfaceReply`）已经删除——
它要求插件描述一棵可序列化的 UI 树，再由宿主翻译成视图，结果是「同一个界面写两遍、
主题与尺寸由两边各自解释」。现在插件直接画自己的窗口内容，宿主只负责开窗、给主题、
管返回栈。

插件在注册表里声明 Surface 的元数据（`NativeSurfaceMeta`），并提供一个
`NativeSurfaceFactory` 产出视图：

| 位置 | 负责什么 |
| --- | --- |
| `flick-plugin` | `NativeSurfaceMeta`：标题、形态、位置、尺寸声明、是否需要搜索框、是否要底栏 |
| `flick-plugin-ui` | 与渲染无关的那一半：创建输入、度量、主题取值、窗口命令 |
| `flick-plugin-ui-gpui` | GPUI 视图本身：`NativeSurfaceFactory` / `NativeSurfaceInit` |

**导航与返回**：视图里调 `NativeSurfaceHost::navigate(plugin_id, surface_id, params)`
表达「跳到另一个 Surface」，返回栈由宿主维护，插件不持有栈。

- 跨插件跳转只有宿主能裁决，会走审批通道；同插件内跳转直接生效。
- 插件在自己的两个 Surface 之间切换（用户点了自己页面上的下一级）用
  `HostCall::SelfSurface { surface_id, params }`：宿主仍然分配新会话、收掉旧会话，
  但不必裁决「能不能开」。它和跨插件跳转是两件事，别混着写。
- 导航参数里宿主会自动注入 `__flick.surface_title` / `__flick.plugin_icon`，
  插件自带参数不要以 `"__flick."` 开头。
- 插件侧没有「返回事件」（视图里发 `back()` 即可）；`on_close` 只在会话真正销毁时触发。
- 面板内可把当前 Surface 分离成独立窗口，插件无感知、无 API 变化（见 6.12.2）。

#### 6.12.2 原生 Surface（自带 GPUI 视图）

插件自己写 GPUI 视图，宿主只给它主题、尺寸声明和一个宿主句柄。界面库分两层：`flick-plugin-ui` 放**与渲染无关**的部分（创建输入、度量、主题取值、字体/图标/屏幕探测、窗口命令），`flick-plugin-ui-gpui` 只放渲染——`&mut App` 只出现在后者。进程外插件拿到的创建输入是同一份数据结构，只是经 IPC 送过去。

宿主按 `(plugin_id, surface_id)` 查工厂，`NativeSurfaceFactory` 定义在 `crates/flick-plugin-ui-gpui/src/registry.rs`（同名文件在 `crates/flick-plugin-ui/src/registry.rs` 里放的是注册表与创建输入）：

```rust
pub trait NativeSurfaceFactory: Send + Sync {
    fn create(&self, init: NativeSurfaceInit<'_>, cx: &mut App) -> NativeSurface;
}

pub struct NativeSurfaceInit<'a> {
    pub plugin_id: &'a str,
    pub surface_id: &'a str,
    pub params: &'a BTreeMap<String, String>,
    pub theme_snapshot: &'a ThemeSnapshot, // 创建时的主题快照
    pub style: &'a SurfaceStyle,           // 宿主配色/间距
    pub host: Rc<dyn SurfaceHost>,         // 导航/返回/关闭/搜索框出口（见下）
    pub data: Option<Arc<dyn PluginDataStore>>, // 本插件的持久化存储（可空）
    pub from_plugin_id: Option<&'a str>,   // 从哪个 Surface 跳转过来
    pub from_surface_id: Option<&'a str>,
}

### 窗口命令：插件只说「要什么」，不关心「谁来做」

插件拿到的出口是协议层的 `SurfaceHost`（`host.close() / navigate() / back() / resize() / notice() / set_status() / …`）。
这些调用**不会**同步落到 gpui 上，而是变成一条条 `flick_plugin_ui::WindowCommand` 排进队列：

```rust
pub enum WindowCommand {
    Close,
    Navigate { plugin_id: String, surface_id: String, params: BTreeMap<String, String> },
    Back,
    SelfSurface { surface_id: String, params: BTreeMap<String, String> }, // 本插件内部的下一级
    Resize { position: Option<(f32, f32)>, size: Option<(f32, f32)> }, // 内容区
    Notice(Option<String>),
    Footer { slot: FooterSlotKind, value: Option<FooterSlot> },
    Call(HostCall),                                                    // 有权限含义的调用
}
```

为什么必须排队：插件通常在**自己的 `render` 里**发起这些调用，此刻视图与窗口正被借用，
同步改窗口要么 panic、要么静默失败。命令先入队，视图渲染结束后由执行者逐条落地。

执行者有两个，共用同一份 `WindowCommand`：

| 形态 | 出口 | 执行者 |
| --- | --- | --- |
| 进程内 Surface | `DeferredHost`（`flick-plugin-ui-gpui/src/deferred_host.rs`） | `NativeSurfaceHost`：一组 `Rc<dyn Fn(&mut App, …)>` 回调，`&mut App` 只在这里出现 |
| 进程外插件 | `IpcHost`（`flick-plugin-runner/src/ipc_ui_host.rs`） | 帧末翻成 IPC 帧发回宿主 |

所以**插件代码里不要出现 `&mut App` 之外的宿主细节**，也不要判断自己跑在哪种形态里：写 `host.set_status(...)`
就行，两种形态语义一致。跨插件跳转（`Navigate` 带非空 `plugin_id`）在两条路上都走 `HostCall::OpenSurface`
的审批通道，不会被当成普通导航静默放行。

底栏写入是命令流的一部分，但由视图自己落地——插件与宿主面板嵌在一起时，底栏就在那块面板的视图里，
没必要绕一圈回来。

/// 底栏一格的内容；`tone` 决定颜色（Info 默认灰、Warning 橙、Error 红）。
pub struct FooterSlot { pub text: String, pub tone: FooterTone }

pub struct NativeSurface {
    pub view: AnyView,
    /// 接管宿主搜索框；`None` 表示本 Surface 不处理搜索输入。
    pub search: Option<SurfaceSearchHandler>,
    pub apply_theme: Option<Box<dyn Fn(&mut App, &ThemeMode, &SurfaceStyle)>>,
    pub apply_theme_snapshot: Option<Box<dyn Fn(&mut App, &ThemeSnapshot, &SurfaceStyle)>>,
}
impl NativeSurface {
    pub fn new(view: AnyView) -> Self;
}

pub type SurfaceSearchHandler = Box<dyn Fn(&mut App, SurfaceSearchEvent<'_>) + 'static>;

pub enum SurfaceSearchEvent<'a> {
    Changed { text: &'a str },   // 用户在宿主搜索框里改了文本
    Cleared,                     // 文本被清空（清空按钮 / 全选删除）
    Submitted { text: &'a str }, // 回车或点搜索图标
}
```

**宿主搜索框（`needs_search` + `with_search`）**：`NativeSurfaceMeta.needs_search = true` 让宿主在面板顶部（独立窗口里在窗口顶部）渲染统一搜索框，`search_placeholder` 设占位文字；工厂里用 `.with_search(...)` 注册回调后，搜索框的输入就交给插件：

```rust
let weak = entity.downgrade();
NativeSurface::new(entity.into()).with_search(Box::new(move |cx, event| {
    let _ = weak.update(cx, |this, cx| this.on_search_event(event, cx));
}))
```

插件**接管**后（注册了 `search` 回调），面板不再把这段输入当成动作查询，回车也不会走宿主的提交逻辑——搜索框完全属于界面。推荐的处理方式：`Changed` 防抖后再查、`Cleared` 立即回空闲态、`Submitted` 跳过防抖立即查；需要把文本改写成规范形式（比如把自然语言解析成结构化查询）时用 `init.host.set_search_text(cx, "…")` 回填，这次写入不会再次触发 `Changed`。

> 只有「以输入框为中心」的界面才该接管搜索框。列表/详情类界面把 `needs_search` 留成 `false` 即可。

**底栏（`footer` + `set_status` / `set_message` / `set_hint`）**：`NativeSurfaceMeta.footer = true` 让宿主在面板（或独立窗口）底部多渲染一条 28px 的三格底栏，按 1:2:1 分成左（状态/结果数）、中（提示/报错）、右（快捷键帮助）。**开关在注册时声明，运行期不能切换**；三格内容由插件随时 push，传 `None` 即清空该格：

```rust
init.host.set_status(cx, Some(FooterSlot::info("12 个文件")));
init.host.set_message(cx, Some(FooterSlot::warning("索引正在重建")));
init.host.set_hint(cx, Some(FooterSlot::info("回车 打开 · esc 关闭")));
```

回调可以在 `render` 期间调用，宿主内部会把状态变更推迟到本轮 effect；三格全空时整条底栏不占高度。
未在注册时声明 `footer` 的 Surface 调用这三个回调不会生效（宿主直接丢弃）。

> 尺寸约定：`SurfacePosition` 里声明的宽高、`Cursor` 对齐的位置都描述**内容区**；独立窗口的顶栏、下内边距与底栏，以及面板内嵌时卡片自己的内边距，都由宿主另算。
> 两种形态**不保证内容区等高**：内嵌形态受「屏高 - 顶部留白 - 底部安全区」约束（要给下方搜索面板让位）；独立窗口是顶层窗口、上限取整屏高度，再压到内嵌的默认内容预算（默认主题下 520）。想要两种形态看起来一致，请声明不超过内嵌可用高度的尺寸。有搜索框（`needs_search = true`）时，面板里那位搜索行就是面板自己的输入行，不会因为换形态多出第二条。

**注册方式**：插件 crate 导出 `pub fn native_factories() -> Vec<(String, String, Arc<dyn NativeSurfaceFactory>)>`（`(plugin_id, surface_id, factory)` 三元组），并在 `plugins/plugins.toml` 里给该插件设 `native = true`；`cargo xtask plugins sync` 生成的桥接 crate 会调用它，把工厂注册进 `NativeSurfaceRegistry`。手写的聚合入口不会被保留——**不要手改 `plugin-bridges/`**。

> 内置插件的原生工厂不走 `plugins.toml`：它们放在 `crates/flick-builtins-gui/`，由 `flick-builtins-gui::register_native(&mut NativeSurfaceRegistry)` 在 daemon 启动时直接注册（当前有 `symbol`、`web_favorite`、`file_search`）。数据驱动部分仍在 `crates/flick-builtins/`，两边共用同一份数据语义。

**主题热更新**：宿主切主题时会对已打开的原生视图调用 `apply_theme` / `apply_theme_snapshot` 回调。插件应把颜色收敛到一个可变状态里，在回调中整体替换再 `cx.notify()`；创建时读 `init.theme_snapshot` 作为初值，**不要**在别处另存一份主题快照。

**独立窗口**：面板内的 Surface 可以被用户分离成独立窗口（面板快捷键）。分离后宿主用同一个工厂、同一份 `params` 重新 `create` 一次视图，插件不需要为「窗口模式」写分支；`host.close()` / `host.back()` 在独立窗口里同样有效（关闭窗口 = 关闭会话）。

**同一份视图，两种外壳**：面板里嵌着的 Surface 与独立窗口用的是同一份渲染代码（`flick_plugin_ui_gpui::DetachedSurfaceView`），区别只在外面那一圈——独立窗口自带顶栏（图标 + 窗口控制），面板内嵌时顶栏就是面板自己那一行，内容区与底栏没有第二套实现。因此：插件写底栏、接管搜索框、请求尺寸，在两种形态下语义完全一致（`host.resize(...)` 描述的是内容区）。

**进程外插件怎么画**：视图代码本身跑在插件进程里（插件自己有一条 GPUI 线程），宿主那边只发一份 `HostMessage::OpenWindow`（主题、尺寸声明、搜索框、底栏开关），插件画好后经 IPC 回报尺寸与关窗请求。所以原生视图**可以跨进程**，前提是插件进程自带 GPUI。

参考实现：`plugins/flick-plugin-host_info/crates/flick-plugin-host_info/src/native.rs`（`impl NativeSurfaceFactory` + `native_factories()`）、`plugins/flick-plugin-emoji`（进程外，自带 GPUI 与窗口）。

### 6.13 能力（Capability，插件间稳定接口）

```rust
pub struct CapabilitySpec {
    pub descriptor: CapabilityDescriptor,
    pub handler: Arc<dyn CapabilityHandler>,
}

#[async_trait]
pub trait CapabilityHandler: Send + Sync {
    async fn invoke(&self, request: CapabilityRequest, ctx: PluginContext)
        -> Result<CapabilityResponse, CapabilityError>;
}

pub struct CapabilityDescriptor {
    pub id: CapabilityId,                    // <namespace>.<name>
    pub version: CapabilityVersion { major: u32 },
    pub title: String,
    pub description: String,
    pub input_schema: InputSchema,
    pub output_schema: InputSchema,
    pub plugin_callable: bool,               // 是否允许其它插件调用
}

pub struct CapabilityDependency {
    pub id: CapabilityId,
    pub requirement: DependencyRequirement,
    pub version: Option<CapabilityVersion>,
}

pub struct CapabilityRequest { pub capability: CapabilityId, pub input: ActionInput }
pub struct CapabilityResponse { pub output: ActionOutcome }

pub enum CapabilityError {
    UnknownCapability { id: String },
    VersionMismatch { id: String, requested: u32, provided: u32 },
    NotDeclared { caller: String, capability: String },
    NotCallable { id: String },
    ProviderUnavailable { plugin_id: String },
    InvalidInput { message: String },
    TimedOut { id: String },
}
```

参考实现：`crates/flick-builtins/src/ocr.rs`。

### 6.14 生命周期

```rust
#[async_trait]
pub trait PluginLifecycle: Send + Sync {
    async fn activate(&self, ctx: PluginContext) -> Result<(), PluginRuntimeError>;
    async fn deactivate(&self) -> Result<(), PluginRuntimeError>;
    fn idle_timeout(&self) -> Option<Duration> { None }
}
```

- `activate`：启动时对全部有生命周期的插件统一调用（`ActionRuntime::activate_all_plugins`）；单插件失败只记录、不阻断其它插件。把扫描/建索引放这里。
- `deactivate` / `idle_timeout`：当前保留接口，运行时尚未强制消费（`deactivate` 无误调用点；`idle_timeout` 无读取点）。

### 6.15 输入 Schema / 图标

```rust
pub enum IconRef { Svg(String), Path(String) }  // 推荐 Svg（随插件分发、无外部依赖）

pub struct InputSchema { pub fields: Vec<InputField> }
pub struct InputField { pub name: String, pub title: String, pub required: bool, pub kind: InputFieldKind }
pub enum InputFieldKind {
    Text { placeholder: Option<String>, default: Option<String> },
    Bool { default: bool },
    Enum { options: Vec<String>, default: Option<String> },
}
impl InputSchema { pub fn empty() -> Self; pub fn single_required_text_field(&self) -> Option<&InputField>; }
```

### 6.16 错误类型

```rust
pub enum ActionError {
    UnknownAction { action_id: String },
    InvalidInput { message: String },
    DeadlineExceeded,
    Cancelled,
    Busy { action_id: String },          // ConcurrencyPolicy::Exclusive 时已有调用在跑
    Unavailable { reason: String },
    UnsupportedSession { reason: String },
    UnknownSurface { plugin_id: String, surface_id: String }, // code: UNKNOWN_SURFACE
    Internal { message: String },
}
impl ActionError { pub fn code(&self) -> &'static str; pub fn user_message(&self) -> String; }

pub enum PluginRegistrationError {
    InvalidManifest { reason: String },  // 空 id / 空 author / 自依赖 / 重复依赖
    NoActions,
    IdCollision { action_id: String },
    NamespaceViolation { action_id: String, plugin_id: String },
    DuplicateSettingKey { key: String },
    SurfaceIdCollision { surface_id: String },
    DependencyMissing { plugin_id: String },
}

pub enum PluginRuntimeError {
    NotActivated, ActivationFailed { reason: String }, DeactivationFailed { reason: String },
    ResourceUnavailable { resource: String }, UnsupportedInput { input_type: String },
    DependencyUnavailable { plugin_id: String }, HandlerPanicked, DeadlineExceeded, Cancelled,
}
```

### 6.17 `validate_manifest` 校验顺序（`flick-plugin/src/manifest.rs`）

1. 空 id → `InvalidManifest`
2. 空 author → `InvalidManifest`
3. setting key 重复 → `DuplicateSettingKey`
4. surface id 重复 → `SurfaceIdCollision`
5. 无 Action → `NoActions`
6. 动作 id 不以 `<plugin_id>.` 开头 → `NamespaceViolation`
7. 自依赖 → `InvalidManifest("plugin depends on itself")`
8. 依赖重复 → `InvalidManifest("duplicate dependency")`

（`ActionId` 冲突需要注册表状态，由 `ActionRegistry` 另行检查。）

`ActionRegistry::register_plugin` 的顺序是：先 `validate_manifest(&manifest, &actions)?` → 再查 `IdCollision` → 通过后才写入注册表。因此上面 8 条一旦命中，插件不会被部分写入。依赖检查**不在**这里，而是在全部注册完成后由 `resolve_dependencies()` 统一做（见 6.9）。

### 6.18 `flick-plugin` 的 re-export 一览

插件作者只需 `use flick_plugin::…`。它转出：

- 契约：`ActionHandler`, `ActionSpec`, `CapabilityHandler`, `CapabilitySpec`, `Plugin`, `PluginLifecycle`, `PluginRegistrationError`, `PluginRuntimeError`, `PluginUiFactory`, `SettingsProvider`, `SurfaceSession`
- 依赖解析：`DependencyResolution`, `resolve_dependencies`, `validate_manifest`
- 领域类型：`ActionDescriptor`, `ActionError`, `ActionId`, `ActionOutcome`, `ActionRequest`, `ActionVisibility`, `Architecture`, `Capability*`, `Category`, `DependencyRequirement`, `ExecutionEventKind`, `ExecutionMode`, `HostInfo`, `InputType`, `OperatingSystem`, `PluginContext`, `PluginDependency`, `PluginKind`, `PluginManifest`, `PluginPaths`, `PluginPlatform`, `SettingDecl`, `SettingKind`, `SurfaceEvent`, `SurfaceKind`, `SurfacePlacement`, `SurfaceSessionId` 等。

**没有 re-export、需要直接从 `flick_domain` 引入的类型**：

| 类型 | 用途 | 引入方式 |
| --- | --- | --- |
| `InputContext` / `SearchResult` | 动态搜索来源的参数与结果（`SearchProvider` 住在宿主侧） | `use flick_domain::{InputContext, SearchResult};` |
| `SearchProvider` / `SearchProviderPlugin` | 实现动态搜索来源时要成对实现的宿主侧 trait | `use flick_domain::{SearchProvider, SearchProviderPlugin};` |
| `SearchProviderDescriptor` | `SearchProvider::descriptor()` 的返回类型 | `use flick_domain::SearchProviderDescriptor;` |

> `ThemeMode`、`Cancellation`、`DependencyStatus`、`PluginDataStore`、`SurfaceOpen`、
> `InvokeOutcome` 等**已经**在 `flick_plugin` 里，不必再依赖 domain。
| `PluginDataError` | `ctx.data_*` 的错误类型 | `use flick_domain::PluginDataError;` |

原生 Surface 的类型来自 `flick-plugin-ui-gpui`：`use flick_plugin_ui_gpui::{NativeSurface, NativeSurfaceFactory, NativeSurfaceInit, register_factory};`，注册表 `NativeSurfaceRegistry` 与窗口词汇在 `flick-plugin-ui`。

---

## 8. 参考实现索引

| 插件 | 文件 | 演示要点 |
| --- | --- | --- |
| Symbol | `crates/flick-builtins/src/symbol/mod.rs` | 纯文本动作 + 原生自绘 Surface（特殊符号），`search_invocable` |
| Emoji | `plugins/flick-plugin-emoji/` | **进程外插件**：独立 crate + `main.rs` + `startup = "Eager"`，界面与内置形态共用 `flick-plugin-ui-gpui` |
| Apps | `crates/flick-builtins/src/apps.rs` | `search_invocable` 搜索动作 + `execution_event` 启动进程 + 附件传参 + 激活期建索引 |
| Web Search | `crates/flick-builtins/src/web_search.rs` | `SearchProvider` + `NeedsInput` 缺参进入搜索模式 |
| OCR | `crates/flick-builtins/src/ocr.rs` | `Capability` 声明与实现 + `ClipboardImage` 输入 + `Exclusive` 并发 |
| ~~Plugin Page~~ | ~~`crates/flick-builtins/src/plugin_page.rs`~~ | 已删除：插件清单改由宿主主页「我的插件」聚合展示（宿主侧 `ActionRuntime::catalog_snapshot()`，插件不可访问） |
| Host Info | `plugins/flick-plugin-host_info/` | 外部插件 + `NativeSurfaceFactory` 原生视图 + 主题回调 + 后台补齐 |
| 外部插件 | `plugins/flick-plugin-clipboard/` | 独立仓库 + `plugins.toml` + 桥接 crate |

---

## 9. 常见陷阱

- **动作 id 忘了加插件前缀** → `NamespaceViolation`。
- **`PluginContext` 里做阻塞 I/O** → 拖慢查询；预取放 `activate`。
- **在 `search_providers()` 里做 I/O / 起任务** → 注册期持锁，阻塞启动。
- **Provider 返回的 `SearchResult` 没有 `target`** → 该行无法点击。
- **想枚举/读取别的插件** → 违反 C3；插件上下文没有任何 catalog API，只能用 `plugin_dependencies` 声明依赖。
- **改了 `plugins.toml` 忘了 `cargo xtask plugins sync`** → 桥接/聚合入口没更新。
- **手改 `plugin-bridges/`** → 下次 sync 会被覆盖。
- **secret 值当普通设置读** → 不在快照里，需 `ctx.secret(key)`。
- **在插件里缓存主题** → 主题热更新时宿主只改下发给 `PluginContext` 的值，插件缓存的旧值不会更新；每次调用期读 `ctx.theme()`。
- **`on_event` 与 `on_event_reply` 都实现且互相调用** → 无限递归；只需就地更新就实现 `on_event`，需要跳转才实现 `on_event_reply`。
- **插件自己维护 Surface 返回栈** → 栈由宿主维护，视图里调 `host.navigate(…)` / `host.back()` 即可。
- **把 `PluginDataError::Unavailable` 当致命错误** → headless/测试环境没有注入存储，应降级为「本次不持久化」。
- **`ctx.platform()` 为 `None` 时直接 unwrap** → 宿主未注入平台能力（如单元测试）应降级；通过 `ctx.platform()?` 或 `if let Some(...)` 使用。
- **插件自己 `#![cfg(target_os)]` 拼 OS 命令打开链接** → 跨平台适配由宿主统一承担；外部插件用 `ctx.platform().open_url()`，内置插件用 `flick_platform::open_url`。
- **`data_*` 的键不带前缀** → `data_list` 无法批量取；用 `前缀/名称` 形式。
- **以为进程外插件画不了界面** → 插件进程可以自带一条 GPUI 线程（参考 `plugins/flick-plugin-emoji`），线协议只传开窗参数与尺寸回报。
- **`native = true` 但没导出 `native_factories()`** → sync 生成的桥接 crate 编译失败。
- **`ActionOutcome::OpenSurface` 里还塞 `content`/`session_id`** → 已收窄为纯跳转请求，内容由插件自己的视图画；旧写法编译不过。
- **以为 `surface_id` 全局唯一** → 它只在插件内唯一；打开/导航时必须带 `plugin_id`。
- **实现了 `Plugin::ui()`** → 它只是早期占位 trait，别实现；Surface 走 `NativeSurfaceRegistry` 注册原生工厂。
- **在 `impl Plugin` 里写 `search_providers()`** → 它已移到宿主侧的 `SearchProviderPlugin`，在 `impl Plugin` 里写会编译不过。
