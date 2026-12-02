# `plugins/` 外部插件目录

这里管理**外部插件仓库**。外部插件的仓库不能直接作为本仓库的 workspace 成员
（会触发 *wrong workspace* 错误），因此 `cargo xtask plugins …` 会为每个插件生成
一层极薄的**桥接 crate**，用**路径依赖**指向插件仓库里的插件 crate，把它们编进本仓库。

```
plugins/
├── plugins.toml                  # 唯一入库的配置文件（本目录其余内容为克隆产物）
├── flick-plugin-clipboard/       # 由 sync/update 克隆的插件仓库（不入库）
└── flick-plugin-host_info/       # 同上
```

## `plugins.toml` 字段

每个插件是 `[plugin.<名字>]` 一个表：

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `path` | 是 | 插件仓库在本地的落盘路径（相对 workspace 根）。 |
| `crate_dir` | 否 | 插件 crate 在插件仓库内的相对路径；留空则自动探测（根目录或一层子目录）。 |
| `plugins` | 是 | 插件 crate 里实现了 `Plugin` 的类型名列表，桥接 crate 按这些名字实例化。 |
| `url` | 否 | 插件仓库地址；目录缺失时按它克隆。缺失且目录不存在会报错。 |
| `rev` | 否 | 固定 commit / tag。配置后**忽略** `branch`，锁定在该版本。 |
| `branch` | 否 | 跟随的远端分支（仅当未配置 `rev` 时生效）。 |
| `enabled` | 是 | 是否启用；只有启用的插件才生成桥接 crate。 |
| `native` | 否 | 是否导出原生 GPUI Surface 工厂（插件 crate 需提供 `native_factories`）。 |

### 版本来源优先级

`rev` > `branch` > **远端默认分支**：

- 有 `rev` → 锁定该 commit/tag；
- 无 `rev`、有 `branch` → 跟随 `origin/<branch>` 最新；
- 两者都没有 → 自动探测远端默认分支（`git ls-remote --symref origin HEAD`）。

示例（跟随分支最新）：

```toml
[plugin.flick-plugin-clipboard]
    path = "plugins/flick-plugin-clipboard"
    crate_dir = "crates/flick-plugin-clipboard"
    plugins = ["ClipboardPlugin"]
    url = "https://github.com/greenhand520/flick-plugin-clipboard.git"
    branch = "main"      # 省略则用远端默认分支
    enabled = true
```

## 命令

```bash
cargo xtask plugins sync      # 克隆缺失仓库 + 按 rev/branch 落位 + 重新生成桥接 crate（不联网更新已有仓库）
cargo xtask plugins update    # 联网把已存在的插件仓库更新到目标版本（rev 锁定 / branch 跟随 / 缺省默认分支）
cargo xtask plugins --check   # 校验生成的桥接 crate 是否与配置一致（CI 用）
cargo xtask plugins test      # 逐个 `cargo test` 已启用的插件
```

- `sync` 对**已存在**的仓库不联网、不移动版本，保证构建可复现；想跟进最新用 `update`。
- `update` 完成后会自动重建桥接 crate 并刷新聚合注册 crate。
- `update` 不会改写 `plugins.toml`（不会自动 bump `rev`）；需要升级固定版本请手动改 `rev`，或去掉 `rev` 改用 `branch`。

## 首次初始化

真实 `plugin-bridges/flick-plugin-register/{Cargo.toml,src/lib.rs}` 与 `Cargo.toml` 的生成区
不入库，全新检出需先运行：

```bash
scripts/bootstrap-plugins.sh
cargo xtask plugins sync
```

## 原生（自绘 GPUI）Surface 工厂为什么由 `native` 开关控制

原生工厂类型 `Arc<dyn flick_ui::native::NativeSurfaceFactory>` 定义在 `flick-ui`（需
`gpui` feature），而插件契约层 `crates/flick-plugin` 是纯契约、不依赖 `tokio` / `gpui`。
因此原生工厂**不放进 `Plugin` trait**；而是由 `plugins.toml` 的 `native = true` 让
`cargo xtask plugins sync` 在桥接 crate 里生成 `native_factories()`，再由宿主注入
`NativeSurfaceRegistry`。UI 依赖只落在桥接层，契约层保持干净。
