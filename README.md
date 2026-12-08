# Flick

Flick 是一个面向 **Wayland** 的桌面启动器 / 快速搜索面板：按下快捷键唤起一个搜索框，输入即搜索（应用、文件、内置动作与插件提供的动作），回车执行。使用 Rust + [gpui](https://github.com/zed-industries/zed)绘制，插件系统可扩展动作与 Surface。**不支持 X11**

> 当前验证环境：**CachyOS / Wayland / GNOME 51 / KDE / niri**，基本界面显示正常，但 Portal `BindShortcuts`
> 在 niri 环境下需要在 niri 配置中手动绑定 `flick toggle`（见下文）。（窗口优先使用 Wayland layer-shell；合成器不支持时回退为最大化透明窗口）。

## 功能与仓库结构（简）

| 目录 | 说明 |
| --- | --- |
| `crates/flick-daemon` | 守护进程：托盘、全局快捷键、IPC、窗口宿主 |
| `crates/flick-cli` | 命令行客户端（二进制名 `flick`） |
| `crates/flick-domain` | 领域类型（动作、路由、设置、插件清单等） |
| `crates/flick-application` | 协调器、面板状态机、端口定义 |
| `crates/flick-runtime` / `flick-plugin` | 插件注册、动作执行、依赖校验 |
| `crates/flick-search` | 搜索评分的纯函数层（匹配档位、拼音、排序、结果合并） |
| `crates/flick-builtins` | 内置插件（echo / host / apps / web search / ocr / 插件页） |
| `crates/flick-builtins-gui` | 需要原生的内置插件视图（插件页的 gpui 实现） |
| `plugin-bridges/` / `xtask` | 外部插件桥接 crate（生成物）与 `cargo xtask` 工具 |
| `crates/flick-platform-linux` | Linux 适配（Portal 快捷键、托盘、host_info、显示器探测） |
| `crates/flick-shell-gpui` / `flick-ui` | gpui 外壳与 UI 组件 |
| `crates/flick-settings` / `flick-data` | 设置系统与持久化 |

## 整体架构与运行流程

### 分层

```
┌─────────────────────────────────────────────────────────────┐
│ 入口层                                                       │
│  flick-daemon（托盘 / 全局快捷键 / IPC / 窗口宿主）           │
│  flick-shell-gpui + flick-ui（gpui 面板、Surface、原生插件视图）│
│  flick-cli（flick search / invoke / hotkeys …）              │
└───────────────┬─────────────────────────────────────────────┘
                │ UiToHost / HostToUi（flick-domain 协议）
┌───────────────▼─────────────────────────────────────────────┐
│ 应用层  flick-application                                    │
│  ApplicationCoordinator（收口 UI 事件、按代次丢弃过期结果）    │
│  PanelState 状态机（输入 / 防抖 / 累积 / 搜索模式 / Surface）  │
│  InvocationService（搜索面板、快捷键、CLI、插件互调的统一入口）│
│  RuntimePort（窄接口，UI 不直接依赖 runtime 实现）             │
└───────────────┬─────────────────────────────────────────────┘
                │ RuntimeAdapter（flick-daemon 中实现 RuntimePort）
┌───────────────▼─────────────────────────────────────────────┐
│ 运行层  flick-runtime + flick-plugin + flick-search          │
│  ActionRegistry（动作 / 插件 / Surface / 能力 / 依赖 / Provider）│
│  ActionRuntime（路由、并行搜索、调用、取消、会话、能力门禁）    │
│  flick-plugin（插件契约与 manifest 校验、依赖解析）            │
│  flick-search（匹配档位、质量分、分类权重、拼音、排序、合并）   │
└───────────────┬─────────────────────────────────────────────┘
                │ Plugin / ActionHandler / CapabilityHandler
┌───────────────▼─────────────────────────────────────────────┐
│ 插件层  flick-builtins / flick-builtins-gui / 第三方插件       │
└─────────────────────────────────────────────────────────────┘

横切：flick-domain（全部共享类型）、flick-data / flick-settings（持久化与设置）、
      flick-ipc（Unix Socket 协议）、flick-platform-linux（Portal / 托盘 / 系统信息）
```

依赖方向严格单向：`domain ← plugin / search ← runtime ← application ← daemon / cli / shell`。UI 与 CLI 只认 `flick-domain` 协议和 `RuntimePort`，不直接触碰注册表；插件只依赖 `flick-plugin` / `flick-domain`，没有访问宿主内部状态的通道。

### 进程与线程模型

- **单守护进程**：`flick-daemon` 内跑一个 Tokio 多线程运行时；gpui 窗口在专用线程（`shell-gpui`）上运行，通过 channel 与 daemon 交换 `UiToHost` / `HostToUi`。
- **CLI 是独立进程**：通过 Unix Socket（`flick-ipc`）与 daemon 通信，走同一套领域协议。
- **注册表并发**：`ActionRegistry` 在 `RwLock` 后，读锁只在查找期间持有、不跨 `.await`；活动调用与 Surface 会话分别用 `tokio::sync::Mutex` 与 `RwLock`。
- **取消是协作式的**：超时或用户取消只触发 `CancellationToken`，不会强杀 handler 任务。

### 启动流程

1. `flick-daemon` 解析配置、初始化日志、创建 Tokio 运行时。
2. 构造 `ActionRuntime`（注入 `HostInfo` 与插件目录），按顺序：
   `register_builtin` → 外部插件桥接注册 → `resolve_dependencies()`（标记依赖不满足的插件并移除其动作，保留 manifest 供诊断）→ `activate_all_plugins()`（生命周期失败只告警）。
3. 打开 Unix Socket 提供 IPC；启用托盘；通过 Portal 绑定全局快捷键（niri 下回退到手动绑定）。
4. 收到唤起请求时创建/显示 gpui 搜索面板。

### 一次搜索

1. 用户输入 → 面板状态机产生 `UiToHost::QueryChanged { generation, input }`（输入含文本、文件、图片等 facet）。
2. `ApplicationCoordinator` **并行**执行两条路径：
   - `route_input`：`ActionRegistry` 收集候选 + frecency 加成 → `flick-search::rank_candidates`（输入兼容过滤、档位匹配、质量分、分类权重、确定性排序）→ 取前 100；
   - `search_invoke`：对所有只读的搜索阶段动作并行调用（150ms 超时），结果转成执行项，插到父动作之后。
3. 结果带 `generation` 回传；协调器只接受**当前代次**的结果，过期批次直接丢弃。
4. 手动输入时结果会跨查询累积（`SearchSession`），Esc 清空输入并结束会话；附件输入则整批替换。

### 一次执行

1. 回车 → `UiToHost::Invoke`（或 `ExecutionActivated`），协调器先做候选身份校验（代次 + 结果集里确实存在该 `item_id` / `action_id`）。
2. `InvocationService` 转成 `ActionRequest` 调 `RuntimePort::invoke`；运行时按截止时间与取消令牌执行 handler。
3. `ActionOutcome` 回传：
   - `Data` / `Text` / `Url` / `File` → 直接展示或交给系统打开；
   - `OpenSurface` → 生成会话，GPUI 侧优先找插件注册的原生视图，未命中回退声明式 `SurfaceNode`；
   - `NeedsInput` → 面板进入搜索模式，补参后重新提交；
   - `Error` → 展示错误信息。
4. Surface 内的事件（搜索变化、提交、关闭）按会话 id 路由回对应插件；执行项交互交给父动作的 handler。

### 插件与能力

- **内置插件**与**第三方插件**都实现同一个 `Plugin` trait，没有特权通道。
- 第三方插件在编译期经 `plugins/plugins.toml` + `cargo xtask plugins sync` 生成桥接 crate 后参与构建。
- 插件之间不直接调用：需要复用的能力以 `CapabilityDescriptor` 声明，调用方在 manifest 里声明 `capability_dependencies`，运行时统一做「存在 / 已声明 / 版本兼容 / 可调用 / 提供方可用 / 30s 超时」门禁。
- 硬约束：插件**不能枚举**宿主已安装的插件列表，只能声明自己依赖哪些插件，由宿主校验。

### 相关文档

- 搜索评分细节：[crates/flick-search/README.md](crates/flick-search/README.md)
- 运行时内部流程：[crates/flick-runtime/README.md](crates/flick-runtime/README.md)

## 依赖（CachyOS / Arch）

CachyOS 与 Arch 的包管理一致，以下命令可直接使用 `pacman`。

### 构建依赖

```bash
sudo pacman -S --needed base-devel rust pkg-config libxkbcommon freetype2
```

- `rust` 需要 **≥ 1.85**（本项目使用 Rust 2024 edition）；用 `rustup` 也可。
- `base-devel` 提供 `gcc` / `make` / `pkg-config` 等编译工具链。

### 运行时依赖

```bash
sudo pacman -S --needed wayland libxkbcommon fontconfig \
  vulkan-icd-loader mesa dbus \
  xdg-desktop-portal xdg-desktop-portal-gnome
```

- `mesa`（或 `nvidia-utils`）：GPU 驱动，gpui 通过 Vulkan/GL 渲染。
- `fontconfig`：启动器用 `fc-match` 解析界面字体。
- `xdg-desktop-portal` + `xdg-desktop-portal-gnome`：全局快捷键（GlobalShortcuts）走 Portal。
- GNOME 下托盘图标需要 **AppIndicator 扩展**：`sudo pacman -S --needed gnome-shell-extension-appindicator`
  （否则托盘不显示，可用 `FLICK_DISABLE_TRAY=1` 显式关闭托盘；面板仍可通过快捷键 / `flick show` 唤起）。

## 构建（release）

```bash
git clone <本仓库地址> flick
cd flick

# 初始化插件注册 crate（仓库只提交 .template，必须先生成真实文件）
./scripts/bootstrap-plugins.sh

# 同步外部插件（没有外部插件时可跳过）
cargo xtask plugins sync

# 编译守护进程与 CLI
cargo build --release --bin flick-daemon --bin flick
```

产物：

- `target/release/flick-daemon`
- `target/release/flick`

## 外部插件

外部插件是一个**独立的 Cargo 仓库**，通过路径依赖编进 Flick；仓库本身不存入插件代码，只保存插件清单 `plugins/plugins.toml` 与一个极薄的桥接 crate（由 `cargo xtask` 生成）。

### 添加一个外部插件

1. 在 `plugins/plugins.toml` 增加一段配置：

   ```toml
   [plugin.flick-plugin-clipboard]
       # 插件仓库在本机的落盘位置（相对仓库根或绝对路径）
       path = "plugins/flick-plugin-clipboard"
       # 插件 crate 在插件仓库内的相对路径，留空则自动探测
       crate_dir = "crates/flick-plugin-clipboard"
       # 插件 crate 中实现了 `Plugin` 的类型名
       plugins = ["ClipboardPlugin"]
       # 仓库地址与固定版本（首次 sync 会用它们 clone）
       url = "https://github.com/greenhand520/flick-plugin-clipboard.git"
       rev = "<commit 或 tag>"
       # 是否导出原生 GPUI Surface 工厂（插件需提供 `native_factories`）
       # native = true
       enabled = true
   ```

2. 同步并编译：

   ```bash
   cargo xtask plugins sync    # 必要时 git clone + checkout rev，然后生成桥接 crate
   cargo build --release --bin flick-daemon
   ```

3. 校验（CI 可用）：

   ```bash
   cargo xtask plugins --check  # 生成结果与 plugins.toml 不一致时以非 0 退出
   cargo xtask plugins test     # 逐个 cargo test 已启用的插件
   ```

### 说明

- 插件仓库**不能**作为本仓库的 workspace 成员（Cargo 会报 `member of the wrong workspace`），所以 `sync` 会生成 `plugin-bridges/flick-plugin-bridge-<name>` 桥接 crate，用路径依赖指向插件 crate，并在 `plugin-bridges/flick-plugin-register` 的生成区里登记注册。
- 生成物（桥接目录、`plugin-bridges/flick-plugin-register/{Cargo.toml,src/lib.rs}`、`Cargo.lock`）都在 `.gitignore` 里，**不要提交**。
- 全新检出必须先跑 `./scripts/bootstrap-plugins.sh`，否则 `cargo` 无法加载 workspace（`plugin-bridges/flick-plugin-register/Cargo.toml` 由该脚本生成）。
- 插件侧的 `flick-plugin` / `flick-domain` / `flick-ui` 依赖通过根 `Cargo.toml` 的 `[patch."https://github.com/greenhand520/flick.git"]` 指回本仓库，避免同一 crate 出现两份实例导致 `dyn Plugin` 类型不匹配。

## 安装

```bash
# 1) 安装二进制（systemd 服务默认从 ~/.cargo/bin 启动）
install -Dm755 target/release/flick-daemon ~/.cargo/bin/flick-daemon
install -Dm755 target/release/flick        ~/.cargo/bin/flick

# 2) 安装 systemd 用户服务
mkdir -p ~/.config/systemd/user
cp crates/flick-daemon/resources/flick.service ~/.config/systemd/user/

# 3) 把图形会话的环境变量导入 systemd 用户管理器（每次登录会话执行一次）
dbus-update-activation-environment --systemd \
  WAYLAND_DISPLAY XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS \
  XDG_CURRENT_DESKTOP XDG_SESSION_TYPE

# 4) 启用并启动
systemctl --user daemon-reload
systemctl --user enable --now flick.service
```

> 若你更希望装到其他路径，改 `~/.cargo/bin` 即可，但同时要改服务文件里的 `ExecStart`。

## 运行与自检

```bash
flick status           # 守护进程状态
flick --json doctor    # 会话 / Portal / IPC 诊断（排障第一步）
flick show             # 直接显示搜索面板（绕过 Portal 快捷键）
flick hide             # 隐藏
flick toggle           # 切换可见性（绑定桌面自定义快捷键的 IPC 回退方案）
flick shortcuts --help # 全局快捷键配置
flick settings --help  # 设置项列出 / 读取 / 写入 / 重置
```

默认快捷键由 Portal 的 `show-search` 绑定；首次使用可用：

```bash
flick shortcuts configure --show-search "Super+Space"
```

### niri 下的快捷键

niri 中 Portal `BindShortcuts` 通常不可用，启动日志会出现 `Portal BindShortcuts failed`；托盘与搜索面板本身正常。把按键交给 niri 处理即可：

```kdl
binds {
    Alt+Space { spawn "flick" "toggle"; }
}
```

改完执行 `niri msg action reload-config`（或重启 niri）。`flick toggle` 走 IPC，不依赖 Portal；也可用 `flick show` / `flick hide` 分别只显示或隐藏。

环境变量：

- `FLICK_DISABLE_TRAY=1`：禁用系统托盘（无 AppIndicator 扩展的桌面建议设置）。

## 许可证

GPL-3.0-or-later，见 [LICENSE](LICENSE)。
