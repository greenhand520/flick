# flick-builtins-gui

内置插件的 **GPUI 原生 Surface 工厂**。这里只放「怎么用 GPUI 画」，不放动作逻辑，也不放声明式回退内容——那些在 [`flick-builtins`](../flick-builtins/README.md)。

## 为什么拆成两个 crate

同一个内置插件（如插件页、Emoji/符号面板）实际上有两套渲染：

1. **声明式 Surface**：`SurfaceContent` + `SurfaceHandler`，任何宿主（含 headless / CLI / 测试）都能渲染，位于 `flick-builtins`；
2. **原生 Surface**：直接用 GPUI 绘制，只有 GUI 宿主能用，位于本 crate。

拆开的核心原因是**依赖方向**：原生工厂类型 `Arc<dyn flick_ui::native::NativeSurfaceFactory>` 定义在 `flick-ui` 的 `gpui` feature 下，如果和动作逻辑放在一起，`flick-builtins` 就会被迫依赖 `flick-ui[gpui]` → `gpui-kit` → `wgpu`，带来两个后果：

- `flick-runtime` / `flick-builtins` 的单元测试也要编整套图形栈（编译时间与内存显著上升）；
- CLI 与任何 headless 场景无法只取用轻量的内置动作。

因此边界固定为：

```
flick-domain → flick-runtime → flick-builtins        （无 gpui / wgpu / tokio 运行时）
                                    ↑            ↑
                          flick-shell-gpui   flick-builtins-gui → flick-ui[gpui] + gpui-kit
                                                      ↑
                                                 flick-daemon（调用 register_native）
```

另外，`flick-plugin` 是纯契约层（不依赖 tokio / gpui），`flick_ui::native::NativeSurfaceFactory` 不能进 `Plugin` trait，只能由桥接层/本 crate 注册，这也是必须有一个 GUI 侧 crate 的原因。

## 文件对应关系

| 关注点 | `flick-builtins`（动作 + 声明式） | `flick-builtins-gui`（原生渲染） |
| --- | --- | --- |
| 插件页 | `src/plugin_page.rs`：Action、`PluginPageSurfaceHandler::render` | `src/plugin_page.rs`：`PluginPageFactory` |
| Emoji / 特殊符号 | `src/symbol/`：Action、`SymbolSurfaceHandler` | `src/symbol.rs`：`EmojiFactory` / `SymbolFactory` |
| 注册入口 | — | `src/lib.rs::register_native(registry)` |

## 约定

- **只放工厂**：`impl NativeSurfaceFactory`、GPUI 视图构建、原生交互回调；不要在这里实现 `ActionHandler` 或业务规则。
- **能不加依赖就不加**：新增依赖前先确认 `flick-builtins` 侧没有更合适的落点。
- **声明式回退保持一致**：本 crate 的原生视图与 `flick-builtins` 里的 `SurfaceHandler::render` 必须表达同一份数据；新增字段时两边同步。
- **Surface id 必须已在插件 manifest 的 `surfaces` 中声明**：注册表按 manifest 过滤，未声明的 id 不会暴露给宿主。
- **注册集中在一个入口**：新增工厂后，在 `src/lib.rs::register_native` 里调用对应的 `register`，由 `flick-daemon` 启动时统一注入 `NativeSurfaceRegistry`。

## 构建与测试

```bash
CARGO_HOME=$PWD/.cargo-home CARGO_TARGET_DIR=$PWD/target cargo test -p flick-builtins-gui
```

本 crate 的测试重点是**工厂注册与视图模型映射**，不依赖真实窗口；涉及真实渲染的用例应放在 `flick-shell-gpui`。
