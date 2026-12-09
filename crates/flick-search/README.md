# flick-search

Flick 的**搜索匹配纯函数层**：把「输入文本 + 输入上下文」变成「可排序的候选与分数」，再把候选投影成 UI 能消费的 `SearchResult`。

本 crate 不做 I/O、不持有注册表、不依赖 tokio。它只依赖 `flick-domain`（领域类型）与 `ib_pinyin`（拼音）。**候选从哪里来、什么时候并行调用插件**由 `flick-runtime` 决定；**要不要发请求、防抖多久**由 `flick-application` 的协调器决定。这样评分规则可以脱离运行时单测，第三方插件也能用同一套规则理解自己的排名。

## 在架构中的位置

```
UI 输入 ──► InputContext（flick-domain：raw_text + facets + 附件）
                │
                ▼
flick-application :: ApplicationCoordinator
      ├─ route_input ──► flick-runtime :: ActionRegistry::search_input
      │                        │  收集候选 + frecency 加成
      │                        ▼
      │                  flick-search :: rank_candidates（本 crate）
      │                        └─ score_action → 分数/字段/高亮区间
      │
      └─ search_invoke ──► 插件搜索阶段动作（并行、150ms 超时）
                               └─ 结果 → merge_execution_batch → 执行项
```

- `flick-runtime` 负责「候选枚举 + 加锁 + 并行调用」，把候选按 `(plugin_id, action_id)` 稳定预排后交给本 crate。
- 本 crate 负责「过滤（visibility）、分档匹配、质量分、分类权重、排序、截断、合并、投影」。
- 协议与 UI 只消费 `SearchResult`；`RouteItem` 是运行时内部的中间形态。

## 一次搜索的完整流程

1. **构造上下文**：`InputContext::from_snapshot` 从 `SearchInputSnapshot` 生成 `raw_text` 与若干 `InputFacet`（PlainText / Url / PathLike / File / ClipboardImage / MathExpression）。
2. **输入兼容过滤 / 入口匹配** `match_input_with_plugin()`（[score.rs:181](src/score.rs#L181)）：按 ① 首词命中动作 keywords/标题 → 功能指令入口；② 首词命中插件 keywords/插件名 → 插件展开入口；③ 按 `input_matchers` 声明顺序取首个命中 → 匹配入口。所需 facet 由 `most_specific_facet()`（[score.rs:802](src/score.rs#L802)）从上下文 facet 中取优先级最高者。
3. **字段匹配** `match_action_fields()`：依次看标题、关键词、插件描述，取「档位最高 → 字段权重最高 → 区间最靠前」的一个。**动作 id 不参与文本匹配**（id 是稳定标识，不应被搜索词命中）。
4. **算分**：`档位基础分 + 字段质量分 + 分类权重`，插件场景再加 `frecency_boost`（0–180，由注册表注入）。
5. **排序** `rank_candidates()`（[rank.rs:46](src/rank.rs#L46)）：`score` 降序 → `category_rank` 升序 → `title_len` 升序 → 稳定保持输入顺序。
6. **截断**：注册表取前 `MAX_ACTION_RESULTS = 100`；单次结果集另有 `MAX_RESULT_ROWS = 200` 的合并上限。
7. **合并执行项** `merge_execution_batch()`：把 `search_invoke` 返回的执行项插到父 Action 之后。
8. **投影** `project_route_item()` / `project_action_match()`：转成 `SearchResult`（含 `highlight`、`facet`、`execution`）。

## 评分模型

### 1. 入口匹配与 facet 选择：`match_input_with_plugin` / `most_specific_facet`

入口与所需 facet 由 `match_input_with_plugin()`（[score.rs:181](src/score.rs#L181)）判定，按以下顺序取**首个命中**：

- ① **功能指令**：查询首词命中动作 `keywords` 或动作标题 → `EntryKind::Keyword`；
- ② **插件关键词**：首词命中插件 `keywords` 或插件名 → `EntryKind::PluginKeyword`（展开该插件公开动作）；
- ③ **匹配指令**：按 `input_matchers` 声明顺序，首个命中者 → `EntryKind::InputType`。

facet 取上下文中最具体者（`most_specific_facet()`，[score.rs:802](src/score.rs#L802)），优先级：

| facet | 优先级 |
| --- | --- |
| PlainText | 0 |
| MathExpression | 1 |
| Url | 2 |
| PathLike | 3 |
| File | 4 |
| ClipboardImage | 5 |

- `InputMatcher::Files` 的 `file_type` 过滤条目类型：`File` 只匹配非目录文件、`Directory` 只匹配目录、`None` 不限；条目数量由 `min_length` / `max_length` 约束（不设则不限）。
- `extensions` 非空时，文件扩展名必须命中（大小写不敏感，可带或不带点；目录天然不通过）；否则若配置 `match_pattern`，用其对显示名做正则匹配；`extensions` 与 `match_pattern` 同时配置时以 `extensions` 为准。

### 2. 匹配档位：`MatchTier`

档位基础分（[score.rs:13](src/score.rs#L13)）：

| 档位 | 基础分 | 含义 |
| --- | ---: | --- |
| `Description` | 100 | 只在描述、分类、作者等弱字段命中（兜底） |
| `Subsequence` | 180 | *（保留档位，当前匹配路径不再产生）* 原「任意位置散列子序列」 |
| `Inner` | 300 | 非词首的子串命中 |
| `PrefixPinyin` | 520 | 拼音前缀命中（查询 ≥ 2 字符） |
| `ShortAcronymExact` | 550 | 两字及以上**中文拼音**首字母缩写完全命中（`yy` → `音乐`） |
| `WordAcronym` | 560 | **结构化词首缩写**完全命中（空格/驼峰/分隔符分词取首字母，`wc` → `WeChat`、`wo` → `WPS Office`、`ws` → `web_search`） |
| `PrefixLiteral` | 600 | 词首前缀命中 |
| `ExactPinyin` | 700 | 全拼完全相等 |
| `ExactLiteral` | 800 | 整字段完全相等 |

匹配顺序（`match_single`，[score.rs:606](src/score.rs#L606)）：

1. 完全相等 → `ExactLiteral`
2. 词首前缀 → `PrefixLiteral`
3. **结构化词首缩写** → `WordAcronym`（查询整串等于「各词首字母」，且查询 ≥ 2 字符、文本至少两段词）
4. 拼音（全拼/首字母/拼音前缀）→ `ExactPinyin` / `ShortAcronymExact` / `PrefixPinyin`
5. 非词首子串（落在词边界的子串仍记为 `PrefixLiteral`，否则 `Inner`）
6. 词首子序列（每个查询字符都落在某个词的词首）→ `Inner`

> **任意位置的散列子序列已移除**：像 `wcat` → `WeChat`、`apsr` → `AppSearch` 这类「只要字符按顺序出现」的宽松命中不再产生（避免误召回）。`Subsequence` 档位仅作为枚举保留，匹配路径不会返回它。

两条防噪规则：
- **单字符 ASCII 查询关闭 `Inner`/子序列匹配**，只允许整词或前缀命中；
- 子序列（词首）匹配只对「≥ 2 个字符且全为字母数字」的查询启用。

**词首缩写（`WordAcronym`）的切词规则**（`word_acronym`，[score.rs:579](src/score.rs#L579)）：按空白、`_`、`-`、`.` 分词，并在「小写/数字 → 大写」的驼峰边界切词，取每段首字符小写拼接；至少两段才构成缩写。例：`WeChat`→`wc`、`WPS Office`→`wo`、`web_search`→`ws`；单段词（`Firefox`）与非 ASCII（`网页搜索`，靠拼音覆盖）不产生缩写。

### 3. 字段质量分：`quality_score`

| 命中字段 | 权重 |
| --- | ---: |
| `Name`（标题） | 40 |
| `Keyword`（关键词/标签） | 25 |
| `Description` | 0 |

> 动作 id 不参与文本匹配，因此 `MatchField::Id` 虽在领域枚举中保留，但评分路径不再产出该字段（其权重 10 仅作历史兼容）。

标题字段额外有**紧凑度奖励**：`20 - max(0, 标题长度 - 查询长度)`，即标题越贴近查询越长分，最多 +20。描述字段永远按 `Description` 档计，不参与更高档位排名。

### 4. 分类权重：`category_weight` / `category_rank`

| 插件分类 | 加权 | 排序秩 |
| --- | ---: | ---: |
| `Category::System` | +70 | 1 |
| `Category::Apps` 或 `flick.builtin.apps` | +60 | 2 |
| 其它第三方插件 | +20 | 4 |
| `flick.builtin.*`（内置） | 0 | 7 |
| 插件展开（保留） | +35 | 3 |

排序秩用于**同分时的稳定排序**，不参与分数本身。

### 5. 总分与排序

```
总分 = 档位基础分 + 字段质量分 + 分类权重 + frecency_boost(0..=180)
排序 = 总分降序 → 分类秩升序 → 标题长度升序 → 输入顺序（稳定）
```

示例：查询 `chr` 命中标题 `Chrome`（长度 6）：

```
600（PrefixLiteral）+ 40（Name）+ 17（20 - (6-3)）+ 0（内置）= 657
```

完全同分时依赖输入顺序；注册表在调用前已按 `(plugin_id, action_id)` 排好，因此结果是确定性的。

### 6. 拼音匹配

- 用 `ib_pinyin` 生成两种表示：**全拼**（`yinyue`）与**首字母**（`yy`）；ASCII 字母数字原样参与，标点忽略。
- 查询必须是纯 ASCII 字母数字且长度 ≤ 64；被匹配文本含非 ASCII 才启用拼音。
- 判定顺序：全拼全等 → `ExactPinyin`(700)；≥2 字符首字母全等 → `ShortAcronymExact`(550)；全拼或首字母前缀 → `PrefixPinyin`(520)。
- 拼音命中**不产生高亮区间**（无法映射回原文位置），`matched_range = None`。
- 转换结果有上限 5000 条的进程内缓存（现由 [`Searcher`](src/searcher.rs) 持有，见下），避免长列表反复计算。

### 7. 多词查询

查询按空白切分。先整体匹配；整体不中且词数 ≥ 2 时，要求**每个词都命中同一字段**，取其中**最差（最低）档位**作为该字段的档位。这样「vscode settings」这类多词输入不会因为一个词精确、另一个词模糊而虚高。

### 8. 高亮区间

字面 / 子串 / 词首子序列命中都会返回字符区间 `(start, end)`（按 `char` 计，非字节），投影成 `SearchHighlight { field, start, end }` 交给 UI 着色。词首缩写（`WordAcronym`）与拼音命中没有区间（无法唯一映射回原文位置）。

## 插件索引与动态 Provider

### 插件索引

`PluginIndex`（[plugin_index.rs](src/plugin_index.rs)）只是插件 id → manifest 的注册表存储，供运行时做注册、依赖解析与目录快照。插件本身不再是搜索结果：插件页 Surface 已删除，插件清单由主页的「我的插件」页展示。

### SearchProvider

`ProviderRegistry`（[provider.rs](src/provider.rs)）登记动态搜索来源（网页搜索、应用列表等）：

- `register` 重复 id 报错且不覆盖；`unregister` / `unregister_plugin` 支持插件卸载。
- `for_query` 只返回本次查询应参与的 Provider：`trigger = None` 始终参与；否则要求查询**第一个词**命中触发词（字面大小写不敏感，或拼音/首字母）。
- Provider 的 `search()` 是异步的，超时/并发由协调器控制；本 crate 不缓存结果。

### `Searcher`（可复用搜索器对象）

[`Searcher`](src/searcher.rs) 把「文本 → 匹配档位 / 拼音」的打分与记忆化拼音缓存收成一个可持有、可注入的句柄，供 `SearchProvider` 实现方与宿主复用同一套规则：

- `Searcher::shared()`：进程内**共享**拼音缓存（默认推荐；拼音是纯记忆化，共享不影响正确性、命中率最高）。
- `Searcher::with_private_cache()`：持有**独立**拼音缓存，仅在确需隔离时使用（如压力测试、独立内存预算）。
- 方法：`score_fields(fields, query)`（一组字段取最高档位）、`any_field_matches(...)`、`trigger_matches(trigger, query)`（只比首词，支持拼音/缩写）、`pinyin_of(text)`。
- 缓存用 `RwLock` 双检降低多 Provider 并发竞争；只读的 `PinyinData` 常量表全局共享一份，不随对象复制。

内置插件 `flick-builtins` 的 apps / web_favorite 都通过 `Searcher` 打分，因此插件搜索与宿主 Action 搜索口径一致。

## 结果合并：`merge_execution_batch`

搜索阶段的执行项（`Execution`）必须紧跟父 Action，规则见 [merge.rs:36](src/merge.rs#L36)：

1. 按 `RouteItemKey`（Action 用 `ActionId`，Execution 用 `(parent_action_id, item_id)`）去重；
2. 同 key 再次出现时**更新内容、分数钉在父分**（不能用「分数更高才替换」，因为执行项原分恒为 0）；
3. 新执行项插到「父项及其已有的同父子项」之后，保持批次内顺序；
4. 找不到父项时追加末尾；
5. 全部处理完后若超过 `MAX_RESULT_ROWS = 200`，按分数保留前 200 并恢复原始相对顺序。

注意：本模块**不做跨查询累积**——累积语义在 `flick-application::presenter` 的 `SearchSession` 里，新查询默认整批替换。

## 对外投影

| 函数 | 输入 | 输出 | 用途 |
| --- | --- | --- | --- |
| `project_action_match` | `ActionDescriptor` + `ActionMatch` | `SearchResult` | 评分阶段直接投影 |
| `project_route_item` | `RouteItem` | `SearchResult` | 运行时中间形态转协议类型 |
| `merge_execution_results` | `Vec<SearchResult>` + 批次 | 就地合并 | 已投影结果的执行项合并 |

`SearchResult` 字段：`id`（执行项用 `item_id`，否则 `action:<id>`）、`title`、`subtitle`、`icon`、`score`、`target`、`group`（执行项填父 id）、`highlight`、`execution`、`facet`。

## 模块清单

| 文件 | 职责 |
| --- | --- |
| [src/lib.rs](src/lib.rs) | 模块声明与公共 API 重导出 |
| [src/score.rs](src/score.rs) | 匹配档位、字段匹配、拼音、词首缩写、质量分、分类权重、输入 facet 选择（约 1478 行，含大量单测） |
| [src/searcher.rs](src/searcher.rs) | `Searcher`：可复用的搜索器对象，封装「文本→档位/拼音」打分与记忆化缓存（共享/私有两种模式），供 `SearchProvider` 与宿主复用 |
| [src/rank.rs](src/rank.rs) | `RankCandidate` → `rank_candidates`：过滤非公开动作、打总分、确定性排序 |
| [src/plugin_index.rs](src/plugin_index.rs) | `PluginIndex`：插件 id → manifest 注册表 |
| [src/provider.rs](src/provider.rs) | `SearchProvider` trait 与 `ProviderRegistry`（触发词过滤） |
| [src/merge.rs](src/merge.rs) | `merge_execution_batch`：执行项插入父项后 + 200 条上限 |
| [src/result.rs](src/result.rs) | 投影成 `SearchResult` 与结果级合并 |

## 测试与常用命令

```bash
cargo test -p flick-search
cargo test -p flick-search score        # 只跑评分相关
cargo doc -p flick-search --open
```

测试覆盖：档位优先级（精确 > 前缀 > 词首缩写 > 拼音 > 子串 > 词首子序列）、字段权重、紧凑度、分类权重、拼音全拼/首字母/前缀、词首缩写（`wc`/`wo`/`ws` 命中，`wcat` 不命中）、多词、单字符防噪、输入 facet 过滤、文件扩展名、插件索引同分排序、执行项合并与 200 条截断。

## 与其他 crate 的关系

- `flick-domain`：`ActionDescriptor`、`InputContext`、`InputFacetKind`、`MatchField`、`RouteItem`、`SearchResult` 等类型来源。
- `flick-runtime`：唯一的调用方，负责候选枚举、加锁、frecency 加成与并行 `search_invoke`。
- `flick-application`：决定何时查询、如何累积（`SearchSession`）与如何展示。
