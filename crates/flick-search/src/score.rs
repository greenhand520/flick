//! 搜索匹配的纯函数层。
//!
//! 这里只负责“文本 → 匹配档位/字段/质量分”和“输入上下文 → 可消费 facet”的
//! 计算，不持有注册表，也不做任何 I/O。注册表负责遍历候选并应用确定性排序。

use flick_domain::{
    ActionDescriptor, Category, FileInput, FileMatchType, InputContext, InputFacet, InputFacetKind,
    InputMatcher, MatchField, PluginManifest,
};

/// 原文匹配档位；数值越高越优先。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchTier {
    /// 只在描述、分类、作者等弱字段命中。
    Description,
    /// 非词首的子串命中。
    Inner,
    /// 任意位置按顺序出现的散列子序列命中（如 `apsr` → `AppSearch`）。
    Subsequence,
    /// 结构化词首缩写完全命中（空格/驼峰/分隔符分词取首字母，如
    /// `wc` → `WeChat`、`wo` → `WPS Office`）。
    WordAcronym,
    /// 拼音前缀命中（阶段 2）。
    PrefixPinyin,
    /// 两字及以上的纯首字母缩写完全命中（阶段 2）。
    ShortAcronymExact,
    /// 词首前缀命中。
    PrefixLiteral,
    /// 全拼完全相等（阶段 2）。
    ExactPinyin,
    /// 整字段完全相等。
    ExactLiteral,
}

impl MatchTier {
    /// 档位基础分。
    pub fn score(self) -> f64 {
        match self {
            Self::Description => 100.0,
            Self::Inner => 300.0,
            Self::Subsequence => 180.0,
            Self::WordAcronym => 560.0,
            Self::PrefixPinyin => 520.0,
            Self::ShortAcronymExact => 550.0,
            Self::PrefixLiteral => 600.0,
            Self::ExactPinyin => 700.0,
            Self::ExactLiteral => 800.0,
        }
    }
}

/// 匹配来源是动作自身字段，还是插件级字段展开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchScope {
    /// 命中动作标题、关键词、id 或描述。
    Action,
    /// 命中插件名/关键词/标签，从而展开该插件所有公开动作。
    PluginExpansion,
}

/// 一个动作在一次搜索中的最终评分。
#[derive(Debug, Clone)]
pub struct ActionMatch {
    /// 档位分 + 字段质量分 + 分类权重。
    pub score: f64,
    /// 该动作消费的输入 facet。
    pub facet: Option<InputFacetKind>,
    /// 最佳命中字段。
    pub matched_field: MatchField,
    /// 最佳命中的字符区间。
    pub matched_range: Option<(usize, usize)>,
    /// 命中的入口（关键词或匹配指令）。
    pub entry: MatchedEntry,
    /// 动作标题长度，用于稳定排序。
    pub title_len: usize,
    /// 分类排序秩；越小越优先。
    pub category_rank: u32,
}

/// uTools cmds 的两种入口种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// 功能指令命中（首词命中 keywords）。
    Keyword,
    /// 匹配指令命中（regex/over/img/files/window）。
    InputType,
    /// 插件名/关键词命中（展开该插件所有公开动作，优先级低于动作自身命中）。
    PluginKeyword,
}

/// 命中一条入口的结果：入口名 + 消费的最具体 facet。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedEntry {
    /// 入口名（关键词入口=动作标题；匹配入口=matcher.label）。
    pub label: String,
    /// 该入口消费的 facet（可能为 `None`，如不需要输入的语境）。
    pub facet: Option<InputFacetKind>,
    /// 入口种类。
    pub kind: EntryKind,
}

/// 单个字段上的文本命中。
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextMatch {
    tier: MatchTier,
    range: Option<(usize, usize)>,
}

/// 字段 + 命中信息。
#[derive(Debug, Clone, Copy)]
struct FieldMatch {
    field: MatchField,
    tier: MatchTier,
    range: Option<(usize, usize)>,
}

/// 对动作与插件做一次评分；没有命中或输入类型不兼容时返回 `None`。
pub fn score_action(
    descriptor: &ActionDescriptor,
    plugin: Option<&PluginManifest>,
    context: &InputContext,
) -> Option<ActionMatch> {
    let query = context.raw_text.trim();
    if query.is_empty() {
        return None;
    }

    let entry = match_input_with_plugin(descriptor, plugin, context)?;
    let facet = entry.facet;
    let allow_inner = !(query.chars().count() == 1 && query.is_ascii());
    let allow_subsequence =
        query.chars().count() >= 2 && query.chars().all(|ch| ch.is_ascii_alphanumeric());

    // 插件关键词命中走 `PluginExpansion` 作用域：以插件名/关键词作为主字段参与打分，
    // 展开该插件下的公开动作（扁平），优先级低于动作自身命中。
    let scope = match entry.kind {
        EntryKind::PluginKeyword => MatchScope::PluginExpansion,
        _ => MatchScope::Action,
    };

    let field_match = match scope {
        MatchScope::Action => {
            match_action_fields(descriptor, plugin, query, allow_inner, allow_subsequence)?
        }
        MatchScope::PluginExpansion => {
            let manifest = plugin?;
            match_plugin_fields(manifest, query, allow_inner, allow_subsequence)?
        }
    };

    let primary_name = match scope {
        MatchScope::Action => descriptor.title.as_str(),
        MatchScope::PluginExpansion => plugin.map(|manifest| manifest.name.as_str()).unwrap_or(""),
    };
    let quality = quality_score(field_match.field, primary_name, query.chars().count());
    let score = field_match.tier.score() + quality + category_weight(plugin, scope);

    Some(ActionMatch {
        score,
        facet,
        matched_field: field_match.field,
        matched_range: field_match.range,
        entry,
        title_len: descriptor.title.chars().count(),
        category_rank: category_rank(plugin, scope),
    })
}

/// 判断动作与当前输入的匹配入口；`None` 表示不召回。
///
/// 保留旧签名，等价于 plugin 为 `None` 的 [`match_input_with_plugin`]。
pub fn match_input(descriptor: &ActionDescriptor, context: &InputContext) -> Option<MatchedEntry> {
    match_input_with_plugin(descriptor, None, context)
}

/// 判断动作与当前输入的匹配入口；`None` 表示不召回。
///
/// 顺序：① 首词命中动作 keywords（或动作标题）→ 功能指令入口（label=title）；
/// ② 命中插件 keywords / 插件名 → 插件关键词入口（label=title，展开该插件动作）；
/// ③ 否则按 `input_matchers` 声明顺序取首个命中 → 匹配入口。
pub fn match_input_with_plugin(
    descriptor: &ActionDescriptor,
    plugin: Option<&PluginManifest>,
    context: &InputContext,
) -> Option<MatchedEntry> {
    let first_word = context.raw_text.split_whitespace().next();
    // ① 功能指令：动作 keywords 或动作标题命中首词。
    if let Some(first) = first_word {
        let mut own: Vec<&str> = descriptor.keywords.iter().map(String::as_str).collect();
        own.push(descriptor.title.as_str());
        if keywords_hit(&own, first) {
            return Some(MatchedEntry {
                label: descriptor.title.clone(),
                facet: most_specific_facet(context),
                kind: EntryKind::Keyword,
            });
        }
    }
    // ② 插件关键词：插件 keywords 或插件名命中首词。
    if let (Some(first), Some(manifest)) = (first_word, plugin) {
        let mut names: Vec<&str> = manifest.keywords.iter().map(String::as_str).collect();
        names.push(manifest.name.as_str());
        if keywords_hit(&names, first) {
            return Some(MatchedEntry {
                label: descriptor.title.clone(),
                facet: most_specific_facet(context),
                kind: EntryKind::PluginKeyword,
            });
        }
    }
    // ③ 匹配指令（声明顺序，首个命中）
    for matcher in &descriptor.input_matchers {
        if let Some(facet) = matcher_hits(matcher, context) {
            return Some(MatchedEntry {
                label: matcher_label(matcher),
                facet,
                kind: EntryKind::InputType,
            });
        }
    }
    None
}

fn matcher_label(matcher: &InputMatcher) -> String {
    match matcher {
        InputMatcher::Regex { label, .. }
        | InputMatcher::Over { label, .. }
        | InputMatcher::Img { label }
        | InputMatcher::Files { label, .. }
        | InputMatcher::Window { label, .. } => label.clone(),
    }
}

/// 单个 matcher 是否命中；命中返回所选 facet（可能为 None）。
fn matcher_hits(matcher: &InputMatcher, context: &InputContext) -> Option<Option<InputFacetKind>> {
    match matcher {
        InputMatcher::Regex { pattern, min_length, max_length, .. } => {
            if !context.has_facet(InputFacetKind::PlainText) {
                return None;
            }
            let text = context.raw_text.as_str();
            if is_universal_regex(pattern) {
                return None;
            }
            let re = match regex::Regex::new(pattern) {
                Ok(re) => re,
                Err(err) => {
                    tracing::warn!("InputMatcher::Regex 正则编译失败 pattern={pattern:?}: {err}");
                    return None;
                }
            };
            if !length_in_range(text.chars().count(), *min_length, *max_length, "Regex") {
                return None;
            }
            if re.is_match(text) {
                Some(Some(InputFacetKind::PlainText))
            } else {
                None
            }
        }
        InputMatcher::Over { exclude, min_length, max_length, .. } => {
            if !context.has_facet(InputFacetKind::PlainText) {
                return None;
            }
            let text = context.raw_text.as_str();
            if !length_in_range(text.chars().count(), *min_length, *max_length, "Over") {
                return None;
            }
            if let Some(ex) = exclude {
                match regex::Regex::new(ex) {
                    Ok(re) => {
                        if re.is_match(text) {
                            return None;
                        }
                    }
                    Err(err) => {
                        tracing::warn!("InputMatcher::Over exclude 正则编译失败 exclude={ex:?}: {err}");
                        return None;
                    }
                }
            }
            Some(Some(InputFacetKind::PlainText))
        }
        InputMatcher::Img { .. } => {
            if context.has_facet(InputFacetKind::ClipboardImage) {
                Some(Some(InputFacetKind::ClipboardImage))
            } else {
                None
            }
        }
        InputMatcher::Files { file_type, extensions, match_pattern, min_length, max_length, .. } => {
            let files: Vec<&FileInput> = context
                .facets
                .iter()
                .filter_map(|f| match f {
                    InputFacet::File { file } => Some(file),
                    _ => None,
                })
                .collect();
            if files.is_empty() {
                return None;
            }
            if !length_in_range(files.len(), *min_length, *max_length, "Files") {
                return None;
            }
            if !extensions.is_empty() && match_pattern.is_some() {
                tracing::warn!("InputMatcher::Files 同时配置 extensions 与 match 时以 extensions 为准");
            }
            let type_ok = |file: &FileInput| match file_type {
                Some(FileMatchType::File) => !file.is_dir,
                Some(FileMatchType::Directory) => file.is_dir,
                None => true,
            };
            let exts_ok = |file: &FileInput| {
                if !extensions.is_empty() {
                    file.extension
                        .as_deref()
                        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                        .is_some_and(|e| {
                            extensions
                                .iter()
                                .any(|c| c.trim_start_matches('.').eq_ignore_ascii_case(&e))
                        })
                } else if let Some(pat) = match_pattern {
                    match regex::Regex::new(pat) {
                        Ok(re) => re.is_match(&file.display_name),
                        Err(err) => {
                            tracing::warn!("InputMatcher::Files match 正则编译失败 pattern={pat:?}: {err}");
                            false
                        }
                    }
                } else {
                    true
                }
            };
            if files.iter().any(|f| type_ok(f) && exts_ok(f)) {
                Some(Some(InputFacetKind::File))
            } else {
                None
            }
        }
        // 本轮 window 恒不命中（无系统窗口探测来源）。
        InputMatcher::Window { .. } => None,
    }
}

fn is_universal_regex(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return true;
    }
    matches!(trimmed, ".*" | "(.+)" | "(.)+" | "[\\s\\S]*" | "(?s).*") || trimmed == "^.*$"
}

fn length_in_range(len: usize, min: Option<usize>, max: Option<usize>, what: &str) -> bool {
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        tracing::warn!("InputMatcher::{what} min_length({min}) > max_length({max})，视为不命中");
        return false;
    }
    if let Some(min) = min
        && len < min
    {
        return false;
    }
    if let Some(max) = max
        && len > max
    {
        return false;
    }
    true
}

/// 文本 → 字段匹配；支持多词“所有词都命中同一字段”。
/// 插件级字段命中：插件名 + 插件 keywords（含下划线拆词）。
/// 用于 `MatchScope::PluginExpansion` 下为展开的动作计算主字段。
fn match_plugin_fields(
    manifest: &PluginManifest,
    query: &str,
    allow_inner: bool,
    allow_subsequence: bool,
) -> Option<FieldMatch> {
    let mut best: Option<FieldMatch> = None;

    if let Some(text_match) = match_text(&manifest.name, query, allow_inner, allow_subsequence) {
        best = choose_best(
            best,
            FieldMatch {
                field: MatchField::Name,
                tier: text_match.tier,
                range: text_match.range,
            },
        );
    }

    for keyword in &manifest.keywords {
        // 插件关键词可能是 `web_search`，其子词命中也要计入。
        for piece in expand_underscore_words(keyword) {
            if let Some(text_match) = match_text(piece, query, allow_inner, allow_subsequence) {
                best = choose_best(
                    best,
                    FieldMatch {
                        field: MatchField::Keyword,
                        tier: text_match.tier,
                        range: text_match.range,
                    },
                );
            }
        }
    }

    best
}

fn match_action_fields(
    descriptor: &ActionDescriptor,
    plugin: Option<&PluginManifest>,
    query: &str,
    allow_inner: bool,
    allow_subsequence: bool,
) -> Option<FieldMatch> {
    let mut best: Option<FieldMatch> = None;

    if let Some(text_match) = match_text(&descriptor.title, query, allow_inner, allow_subsequence) {
        best = choose_best(
            best,
            FieldMatch {
                field: MatchField::Name,
                tier: text_match.tier,
                range: text_match.range,
            },
        );
    }

    for keyword in &descriptor.keywords {
        if let Some(text_match) = match_text(keyword, query, allow_inner, allow_subsequence) {
            best = choose_best(
                best,
                FieldMatch {
                    field: MatchField::Keyword,
                    tier: text_match.tier,
                    range: text_match.range,
                },
            );
        }
    }

    // 注意：动作 id 不参与文本匹配（id 是稳定标识，不应被搜索词命中）。

    if let Some(manifest) = plugin
        && !manifest.profile.description.is_empty()
        && let Some(text_match) = match_text(
            &manifest.profile.description,
            query,
            allow_inner,
            allow_subsequence,
        )
    {
        best = choose_best(
            best,
            FieldMatch {
                field: MatchField::Description,
                // 描述字段只作为兜底档，不参与 EXACT/PREFIX/INNER 排名。
                tier: MatchTier::Description,
                range: text_match.range,
            },
        );
    }

    best
}

/// 判断文本是否命中查询（字面 / 拼音，按「非内部子串、非子序列」的严格口径）。
pub fn text_matches(text: &str, query: &str) -> bool {
    match_text(text, query, false, false).is_some()
}

/// 判断 Provider 触发词是否命中查询的第一个词。
///
/// 只比较第一个词，避免 `duck` 触发词在 `duckduckgo` 之类的长查询里误命中；
/// 支持中文触发词的拼音全拼与首字母缩写（复用 [`match_text`]）。
pub fn trigger_matches(trigger: &str, query: &str) -> bool {
    let trigger = trigger.trim();
    let first_word = query.split_whitespace().next().unwrap_or("").trim();
    if trigger.is_empty() || first_word.is_empty() {
        return false;
    }
    if trigger.eq_ignore_ascii_case(first_word) {
        return true;
    }
    text_matches(trigger, first_word)
}

/// 把含下划线的纯 ASCII 英文词拆成子词 + 原词；中文/无下划线/非 ASCII 原样返回。
/// 例：`web_search` → `["web_search", "web", "search"]`；`网页搜索` → `["网页搜索"]`。
fn expand_underscore_words(word: &str) -> Vec<&str> {
    if word.is_ascii() && word.contains('_') {
        let mut out = vec![word];
        out.extend(word.split('_').filter(|s| !s.is_empty()));
        out
    } else {
        vec![word]
    }
}

/// 候选词集（自动含下划线拆词）任一命中 query 首词。
fn keywords_hit(candidates: &[&str], first_word: &str) -> bool {
    candidates
        .iter()
        .flat_map(|c| expand_underscore_words(c))
        .any(|w| trigger_matches(w, first_word))
}


/// 在字段文本中匹配查询；支持多词匹配。
pub(crate) fn match_text(
    text: &str,
    query: &str,
    allow_inner: bool,
    allow_subsequence: bool,
) -> Option<TextMatch> {
    if query.trim().is_empty() {
        return None;
    }

    let text_lower = text.to_lowercase();
    let query_lower = query.to_lowercase();
    // 词首缩写需要原始大小写判断驼峰边界（小写会丢信息）。
    let acronym = word_acronym(text);

    if let Some(found) = match_single(
        &text_lower,
        &query_lower,
        acronym.as_deref(),
        allow_inner,
        allow_subsequence,
    ) {
        return Some(found);
    }

    let terms: Vec<&str> = query_lower.split_whitespace().collect();
    if terms.len() < 2 {
        return None;
    }

    let mut best: Option<TextMatch> = None;
    for term in terms {
        let found = match_single(
            &text_lower,
            term,
            acronym.as_deref(),
            allow_inner,
            allow_subsequence,
        )?;
        if best.is_none_or(|current| found.tier < current.tier) {
            best = Some(found);
        }
    }
    best
}

/// 在字段文本中匹配查询，返回命中档位（供 [`crate::searcher::Searcher`] 复用）。
pub(crate) fn match_text_tier(
    text: &str,
    query: &str,
    allow_inner: bool,
    allow_subsequence: bool,
) -> Option<MatchTier> {
    match_text(text, query, allow_inner, allow_subsequence).map(|tm| tm.tier)
}

/// 提取文本的结构化词首缩写：按空格 / 下划线 / 连字符 / 点号分词，并在
/// 小写→大写（驼峰）边界切词，取每段首字符小写拼接。
///
/// 至少两段词才返回缩写（单词无缩写意义）；非 ASCII 字符原样不计入切词边界。
/// 例：`WeChat` → `Some("wc")`；`WPS Office` → `Some("wo")`；
/// `Firefox` → `None`（单段）；`网页搜索` → `None`。
fn word_acronym(text: &str) -> Option<String> {
    let mut segments: Vec<char> = Vec::new();
    let mut prev: Option<char> = None;
    let mut at_boundary = true; // 下一个字母数字字符是新词的首字符。
    for ch in text.chars() {
        if ch.is_whitespace() || matches!(ch, '_' | '-' | '.') {
            at_boundary = true;
            prev = Some(ch);
            continue;
        }
        let camel = matches!(prev, Some(p) if (p.is_lowercase() || p.is_ascii_digit()) && ch.is_uppercase());
        if (at_boundary || camel) && ch.is_ascii_alphanumeric() {
            let c = ch.to_ascii_lowercase();
            if segments.last().copied() != Some(c) {
                segments.push(c);
            }
        }
        at_boundary = false;
        prev = Some(ch);
    }
    if segments.len() < 2 {
        return None;
    }
    Some(segments.into_iter().collect())
}

/// 单段文本匹配：完全相等 → 词首前缀 → 非词首子串 → 词首子序列。
fn match_single(
    text: &str,
    query: &str,
    acronym: Option<&str>,
    allow_inner: bool,
    allow_subsequence: bool,
) -> Option<TextMatch> {
    if text == query {
        return Some(TextMatch {
            tier: MatchTier::ExactLiteral,
            range: Some((0, query.chars().count())),
        });
    }

    if text.starts_with(query) {
        return Some(TextMatch {
            tier: MatchTier::PrefixLiteral,
            range: Some((0, query.chars().count())),
        });
    }

    // 结构化词首缩写：`wc`→`WeChat`、`wo`→`WPS Office`。查询整串等于各词首字母
    // 时命中（高置信、误命中低）；至少两段词才构成缩写，避免单词误命中。
    if let Some(acronym) = acronym
        && query.chars().count() >= 2
        && query == acronym
    {
        return Some(TextMatch {
            tier: MatchTier::WordAcronym,
            range: None,
        });
    }

    // 拼音（全拼 / 首字母缩写 / 拼音前缀）—— 设计文档 §4.2 阶段 2。
    if let Some(tier) = match_pinyin(text, query) {
        return Some(TextMatch { tier, range: None });
    }

    if allow_inner
        && let Some(byte_index) = text.find(query)
    {
        let at_word_start = byte_index == 0
            || text[..byte_index]
                .chars()
                .next_back()
                .map(|ch| !ch.is_alphanumeric())
                .unwrap_or(true);
        let tier = if at_word_start {
            MatchTier::PrefixLiteral
        } else {
            MatchTier::Inner
        };
        return Some(TextMatch {
            tier,
            range: Some((
                text[..byte_index].chars().count(),
                text[..byte_index + query.len()].chars().count(),
            )),
        });
    }

    if allow_inner && allow_subsequence {
        // 仅保留「词首子序列」：每个查询字符都必须落在某个词的词首（如
        // `apsr` → `AppSearch`、`bsp` → `Base Power`）。任意位置的散列子序列
        // （如 `wcat` → `WeChat`）不再命中，避免宽松误召回。
        if let Some(range) = word_subsequence_range(text, query) {
            return Some(TextMatch {
                tier: MatchTier::Inner,
                range: Some(range),
            });
        }
    }

    None
}

/// 词首子序列匹配；返回首字符到末字符的字符区间。
fn word_subsequence_range(text: &str, query: &str) -> Option<(usize, usize)> {
    let mut query_chars = query.chars();
    let mut current = query_chars.next()?;
    let mut start_byte = None;

    for (byte_index, ch) in text.char_indices() {
        if ch != current {
            continue;
        }
        let at_word_start = byte_index == 0
            || text[..byte_index]
                .chars()
                .next_back()
                .map(|prev| !prev.is_alphanumeric())
                .unwrap_or(true);
        if !at_word_start {
            continue;
        }

        if start_byte.is_none() {
            start_byte = Some(byte_index);
        }
        let end_byte = byte_index + ch.len_utf8();

        match query_chars.next() {
            Some(next) => current = next,
            None => {
                let start = start_byte?;
                return Some((
                    text[..start].chars().count(),
                    text[..end_byte].chars().count(),
                ));
            }
        }
    }

    None
}

/// 拼音匹配：返回命中档位，不返回高亮区间（拼音命中不映射回原文区间）。
///
/// 实现已移到 [`crate::searcher::Searcher`]（对象化 + 可注入缓存）；这里保留
/// 自由函数签名，内部走进程内共享的默认 `Searcher`，与插件侧共用同一份缓存。
fn match_pinyin(text: &str, query: &str) -> Option<MatchTier> {
    crate::searcher::default_searcher().match_pinyin(text, query)
}

/// 文本 → `(全拼, 首字母)`（无缓存）。保留供测试与内部复用。
#[cfg(test)]
fn compute_pinyin(text: &str) -> (String, String) {
    crate::searcher::compute_pinyin_uncached(text)
}

/// 字段质量分：字段基础权重 + 标题紧凑度奖励。
fn quality_score(field: MatchField, primary_name: &str, query_len: usize) -> f64 {
    let field_weight = match field {
        MatchField::Name => 40.0,
        MatchField::Keyword => 25.0,
        MatchField::Id => 10.0,
        MatchField::Description => 0.0,
    };

    let compactness = if field == MatchField::Name {
        let title_len = primary_name.chars().count();
        (20usize.saturating_sub(title_len.saturating_sub(query_len))) as f64
    } else {
        0.0
    };

    field_weight + compactness
}

/// 分类权重。
fn category_weight(plugin: Option<&PluginManifest>, scope: MatchScope) -> f64 {
    if scope == MatchScope::PluginExpansion {
        return 35.0;
    }

    let Some(manifest) = plugin else {
        return 0.0;
    };

    if manifest.profile.categories.contains(&Category::System) {
        70.0
    } else if manifest.profile.categories.contains(&Category::Apps) || is_apps_plugin(manifest) {
        60.0
    } else if manifest.id.starts_with("flick.builtin.") {
        0.0
    } else {
        20.0
    }
}

/// 分类排序秩；越小越靠前。
fn category_rank(plugin: Option<&PluginManifest>, scope: MatchScope) -> u32 {
    if scope == MatchScope::PluginExpansion {
        return 3;
    }

    let Some(manifest) = plugin else {
        return 7;
    };

    if manifest.profile.categories.contains(&Category::System) {
        1
    } else if manifest.profile.categories.contains(&Category::Apps) || is_apps_plugin(manifest) {
        2
    } else if manifest.id.starts_with("flick.builtin.") {
        7
    } else {
        4
    }
}

fn is_apps_plugin(manifest: &PluginManifest) -> bool {
    manifest.id == "flick.builtin.apps"
}

/// 上下文中最具体的 facet；用于没有声明 supported_inputs 的动作。
fn most_specific_facet(context: &InputContext) -> Option<InputFacetKind> {
    context
        .facets
        .iter()
        .map(InputFacet::kind)
        .max_by_key(facet_priority)
}

fn facet_priority(kind: &InputFacetKind) -> u8 {
    match kind {
        InputFacetKind::PlainText => 0,
        InputFacetKind::MathExpression => 1,
        InputFacetKind::Url => 2,
        InputFacetKind::PathLike => 3,
        InputFacetKind::File => 4,
        InputFacetKind::ClipboardImage => 5,
    }
}

/// 选择两个字段匹配中更优的一个。
fn choose_best(current: Option<FieldMatch>, candidate: FieldMatch) -> Option<FieldMatch> {
    match current {
        Some(existing) if !field_match_better(candidate, existing) => Some(existing),
        _ => Some(candidate),
    }
}

/// 比较两个字段匹配；档位优先，其次字段质量，再其次区间起点更小者。
fn field_match_better(candidate: FieldMatch, current: FieldMatch) -> bool {
    candidate.tier > current.tier
        || (candidate.tier == current.tier
            && field_weight(candidate.field) > field_weight(current.field))
        || (candidate.tier == current.tier
            && field_weight(candidate.field) == field_weight(current.field)
            && range_start(candidate.range) < range_start(current.range))
}

fn field_weight(field: MatchField) -> u8 {
    match field {
        MatchField::Name => 40,
        MatchField::Keyword => 25,
        MatchField::Id => 10,
        MatchField::Description => 0,
    }
}

fn range_start(range: Option<(usize, usize)>) -> usize {
    range.map(|(start, _)| start).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{
        ActionDescriptor, ActionId, ConcurrencyPolicy, InputContext, InputSource, PluginStartup,
        QueryGeneration, SearchInputSnapshot,
    };

    fn context(text: &str) -> InputContext {
        InputContext::from_snapshot(
            QueryGeneration::INITIAL,
            &SearchInputSnapshot::text(text, InputSource::Manual),
        )
    }

    fn descriptor(title: &str, keywords: &[&str]) -> ActionDescriptor {
        ActionDescriptor::new(
            ActionId::from_static("demo.plugin.v1.action"),
            title,
            keywords
                .iter()
                .map(|keyword| (*keyword).to_string())
                .collect(),
            ConcurrencyPolicy::Parallel,
        )
    }

    #[test]
    fn keyword_entry_matches_first_word_only() {
        let d = descriptor("Demo", &["gg", "谷歌"]);
        // 首词 "gg" 命中关键词 → Keyword 入口
        assert_eq!(
            score_action(&d, None, &context("gg")).unwrap().entry.kind,
            EntryKind::Keyword
        );
        // 拼音 gu 命中 "谷歌"
        assert_eq!(
            score_action(&d, None, &context("gu")).unwrap().entry.kind,
            EntryKind::Keyword
        );
        // 首词 rust 不是关键词、又无 matcher → 该动作不被召回
        assert!(score_action(&d, None, &context("rust")).is_none());
    }

    #[test]
    fn title_match_yields_keyword_entry() {
        // 标题 "Demo"、关键词 "zzz"，输入 "demo" 命中标题 → 现作为功能指令入口（标题并入候选）。
        let d = descriptor("Demo", &["zzz"]);
        assert_eq!(
            score_action(&d, None, &context("demo")).unwrap().entry.kind,
            EntryKind::Keyword
        );
        assert_eq!(
            score_action(&d, None, &context("demo")).unwrap().entry.label,
            "Demo"
        );
    }

    fn desc_with(matchers: Vec<flick_domain::InputMatcher>) -> ActionDescriptor {
        let mut d = ActionDescriptor::new(
            ActionId::from_static("demo.m"),
            "演示",
            vec!["gg".into(), "谷歌".into()],
            ConcurrencyPolicy::Parallel,
        );
        d.input_matchers = matchers;
        d
    }

    #[test]
    fn over_matches_plain_text_with_label() {
        let d = desc_with(vec![InputMatcher::Over {
            label: "百度一下".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }]);
        let m = super::match_input(&d, &context("随便什么")).expect("over 应命中");
        assert_eq!(m.label, "百度一下");
        assert_eq!(m.kind, super::EntryKind::InputType);
        assert_eq!(m.facet, Some(InputFacetKind::PlainText));
    }

    #[test]
    fn over_exclude_blocks() {
        let d = desc_with(vec![InputMatcher::Over {
            label: "x".into(),
            exclude: Some("\\n".into()),
            min_length: None,
            max_length: None,
        }]);
        assert!(super::match_input(&d, &context("a\nb")).is_none());
    }

    #[test]
    fn regex_matches_and_respects_length() {
        let d = desc_with(vec![InputMatcher::Regex {
            label: "网址".into(),
            pattern: "^https?://".into(),
            min_length: None,
            max_length: None,
        }]);
        assert!(super::match_input(&d, &context("https://a.com")).is_some());
        assert!(super::match_input(&d, &context("ftp://a.com")).is_none());

        let d2 = desc_with(vec![InputMatcher::Regex {
            label: "短".into(),
            pattern: ".*".into(),
            min_length: Some(5),
            max_length: Some(6),
        }]);
        // 万能正则 .* 视为不命中
        assert!(super::match_input(&d2, &context("abcd")).is_none());
        assert!(super::match_input(&d2, &context("abcdefgh")).is_none());
    }

    #[test]
    fn universal_regex_is_ignored() {
        for p in ["", ".*", "(.+)", "[\\s\\S]*"] {
            let d = desc_with(vec![InputMatcher::Regex {
                label: "u".into(),
                pattern: p.into(),
                min_length: None,
                max_length: None,
            }]);
            assert!(
                super::match_input(&d, &context("anything")).is_none(),
                "pattern {p:?} 应被忽略"
            );
        }
    }

    #[test]
    fn invalid_regex_does_not_panic_and_skips_to_next_matcher() {
        let d = desc_with(vec![
            InputMatcher::Regex {
                label: "坏".into(),
                pattern: "(".into(),
                min_length: None,
                max_length: None,
            },
            InputMatcher::Over {
                label: "兜底".into(),
                exclude: None,
                min_length: None,
                max_length: None,
            },
        ]);
        let m = super::match_input(&d, &context("hello")).expect("坏正则跳过后 over 命中");
        assert_eq!(m.label, "兜底");
    }

    #[test]
    fn img_matches_clipboard_image() {
        let d = desc_with(vec![InputMatcher::Img { label: "识别".into() }]);
        let img = InputContext::from_snapshot(
            QueryGeneration::INITIAL,
            &SearchInputSnapshot::clipboard_image(
                flick_domain::ImageData {
                    mime: "image/png".into(),
                    bytes: vec![1, 2],
                },
                InputSource::Manual,
            ),
        );
        let m = super::match_input(&d, &img).expect("img 应命中图片");
        assert_eq!(m.facet, Some(InputFacetKind::ClipboardImage));
    }

    #[test]
    fn files_matches_by_extension_and_max_length() {
        let mk = |n: usize| {
            let files: Vec<FileInput> = (0..n)
                .map(|i| FileInput {
                    uri: format!("file:///a{i}.png"),
                    display_name: format!("a{i}.png"),
                    extension: Some("png".into()),
                    is_dir: false,
                    mime: None,
                })
                .collect();
            InputContext::from_snapshot(
                QueryGeneration::INITIAL,
                &SearchInputSnapshot::files(files, InputSource::DragDrop),
            )
        };
        let d = desc_with(vec![InputMatcher::Files {
            label: "图片".into(),
            file_type: Some(flick_domain::FileMatchType::File),
            extensions: vec!["png".into()],
            match_pattern: None,
            min_length: None,
            max_length: Some(1),
        }]);
        assert!(super::match_input(&d, &mk(1)).is_some(), "1 文件应命中");
        assert!(super::match_input(&d, &mk(2)).is_none(), "2 文件超 max=1 不命中");

        let d2 = desc_with(vec![InputMatcher::Files {
            label: "图片".into(),
            file_type: None,
            extensions: vec!["png".into()],
            match_pattern: None,
            min_length: None,
            max_length: None,
        }]);
        assert!(super::match_input(&d2, &mk(2)).is_some(), "不限个数应命中");
    }

    #[test]
    fn window_never_matches() {
        let d = desc_with(vec![InputMatcher::Window {
            label: "置顶".into(),
            app: vec!["x.exe".into()],
            title: None,
        }]);
        assert!(super::match_input(&d, &context("anything")).is_none());
    }

    #[test]
    fn keyword_entry_takes_priority_over_matcher() {
        let d = desc_with(vec![InputMatcher::Over {
            label: "搜索".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }]);
        let m = super::match_input(&d, &context("gg 淘宝")).expect("首词 gg 命中关键词");
        assert_eq!(m.kind, super::EntryKind::Keyword);
        assert_eq!(m.label, "演示");
    }

    #[test]
    fn empty_matchers_match_nothing() {
        let d = desc_with(vec![]);
        assert!(super::match_input(&d, &context("任何")).is_none());
    }

    #[test]
    fn exact_beats_prefix_beats_inner() {
        let exact = match_text("Echo", "echo", true, true).unwrap();
        let prefix = match_text("Echo Hello", "echo", true, true).unwrap();
        let inner = match_text("Xecho", "echo", true, true).unwrap();

        assert_eq!(exact.tier, MatchTier::ExactLiteral);
        assert_eq!(prefix.tier, MatchTier::PrefixLiteral);
        assert_eq!(inner.tier, MatchTier::Inner);
        assert!(exact.tier.score() > prefix.tier.score());
        assert!(prefix.tier.score() > inner.tier.score());
    }

    #[test]
    fn description_is_fallback_tier() {
        let found = match_text("a plugin that echoes text", "echo", true, true).unwrap();
        assert_eq!(found.tier, MatchTier::PrefixLiteral);

        let mut descriptor = descriptor("Unrelated", &[]);
        descriptor.input_matchers = vec![InputMatcher::Over {
            label: "Unrelated".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        let plugin = PluginManifest {
            id: "demo.plugin".into(),
            name: "Demo".into(),
            author: "Demo".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: flick_domain::PluginProfile {
                description: "echo helper".into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: PluginStartup::default(),
            actions: Vec::new(),
        };
        let action_match = score_action(&descriptor, Some(&plugin), &context("echo")).unwrap();
        assert_eq!(action_match.matched_field, MatchField::Description);
    }

    #[test]
    fn plugin_keyword_recalls_actions_as_plugin_keyword_entry() {
        // 插件 keywords 命中 → 该插件动作以 PluginKeyword 入口召回（扁平展开）。
        let mut descriptor = ActionDescriptor::new(
            ActionId::from_static("other.plugin.v1.action"),
            "Unrelated",
            vec!["kw".into()],
            ConcurrencyPolicy::Parallel,
        );
        descriptor.input_matchers = vec![InputMatcher::Over {
            label: "Unrelated".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        let plugin = PluginManifest {
            id: "demo.plugin".into(),
            name: "Demo".into(),
            author: "Demo".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: vec!["demo".into()],
            icon: None,
            profile: flick_domain::PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],

            capabilities: vec![],
            capability_dependencies: vec![],
            startup: PluginStartup::default(),
            actions: Vec::new(),
        };
        let m = score_action(&descriptor, Some(&plugin), &context("demo"))
            .expect("插件关键词命中应召回动作");
        assert_eq!(m.entry.kind, EntryKind::PluginKeyword);
    }

    #[test]
    fn pinyin_full_prefix_and_acronym_match_chinese_text() {
        // 火狐浏览器 -> 全拼 huohuliulanqi，首字母 hhllq
        let text = "火狐浏览器";
        assert_eq!(
            compute_pinyin(text),
            ("huohuliulanqi".to_string(), "hhllq".to_string())
        );
        assert_eq!(
            match_pinyin(text, "huohuliulanqi"),
            Some(MatchTier::ExactPinyin)
        );
        assert_eq!(match_pinyin(text, "huohu"), Some(MatchTier::PrefixPinyin));
        assert_eq!(
            match_pinyin(text, "hhllq"),
            Some(MatchTier::ShortAcronymExact)
        );
        assert_eq!(match_pinyin(text, "zzz"), None);
        // 纯 ASCII 文本走原文匹配，不做拼音。
        assert_eq!(match_pinyin("Firefox", "fire"), None);
    }

    #[test]
    fn pinyin_tier_scores_rank_between_literal_tiers() {
        assert!(MatchTier::ExactPinyin.score() > MatchTier::PrefixLiteral.score());
        assert!(MatchTier::ExactLiteral.score() > MatchTier::ExactPinyin.score());
        assert!(MatchTier::PrefixLiteral.score() > MatchTier::ShortAcronymExact.score());
        assert!(MatchTier::ShortAcronymExact.score() > MatchTier::PrefixPinyin.score());
        assert!(MatchTier::PrefixPinyin.score() > MatchTier::Inner.score());
    }

    #[test]
    fn multi_term_matches_only_when_all_terms_match() {
        assert!(match_text("Search Notes", "search notes", true, true).is_some());
        assert!(match_text("Search Notes", "search missing", true, true).is_none());
    }

    fn file_input(name: &str) -> FileInput {
        FileInput {
            uri: format!("file:///tmp/{name}"),
            display_name: name.into(),
            extension: name.rsplit_once('.').map(|(_, ext)| ext.to_string()),
            is_dir: false,
            mime: None,
        }
    }
    fn files_ctx(files: Vec<FileInput>) -> InputContext {
        InputContext::from_snapshot(
            QueryGeneration::INITIAL,
            &SearchInputSnapshot::files(files, InputSource::DragDrop),
        )
    }

    #[test]
    fn over_matches_non_keyword_text() {
        let mut d = descriptor("Echo", &["echo"]);
        d.input_matchers = vec![InputMatcher::Over {
            label: "Echo".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        // "hello" 不是关键词，走 Over 匹配入口
        assert_eq!(
            match_input(&d, &context("hello")),
            Some(MatchedEntry {
                label: "Echo".into(),
                facet: Some(InputFacetKind::PlainText),
                kind: EntryKind::InputType,
            })
        );
    }

    #[test]
    fn regex_url_matcher_rejects_mismatch() {
        let mut d = descriptor("Open URL", &["url"]);
        d.input_matchers = vec![InputMatcher::Regex {
            label: "网址".into(),
            pattern: "^https?://".into(),
            min_length: None,
            max_length: None,
        }];
        assert!(match_input(&d, &context("plain text")).is_none());
        assert!(match_input(&d, &context("https://example.com")).is_some());
    }

    #[test]
    fn files_matcher_extension_filter() {
        let mut d = descriptor("Open Rust", &["rust"]);
        d.input_matchers = vec![InputMatcher::Files {
            label: "Rust 文件".into(),
            file_type: Some(flick_domain::FileMatchType::File),
            extensions: vec!["rs".into()],
            match_pattern: None,
            min_length: None,
            max_length: None,
        }];
        assert!(match_input(&d, &files_ctx(vec![file_input("main.rs")])).is_some());
        assert!(match_input(&d, &files_ctx(vec![file_input("notes.txt")])).is_none());
    }

    #[test]
    fn files_matcher_file_type_and_count_constraints() {
        let one = files_ctx(vec![file_input("a.txt")]);
        let many = files_ctx(vec![file_input("a.txt"), file_input("b.txt")]);

        // file_type=File + max_length=1：单文件命中、多文件不命中
        let mut single = descriptor("Open", &["open"]);
        single.input_matchers = vec![InputMatcher::Files {
            label: "单文件".into(),
            file_type: Some(flick_domain::FileMatchType::File),
            extensions: vec![],
            match_pattern: None,
            min_length: None,
            max_length: Some(1),
        }];
        assert!(match_input(&single, &one).is_some(), "单文件应命中");
        assert!(match_input(&single, &many).is_none(), "超 max=1 不命中");

        // 不限个数：多文件也命中
        let mut many_ok = descriptor("Open", &["open"]);
        many_ok.input_matchers = vec![InputMatcher::Files {
            label: "文件".into(),
            file_type: None,
            extensions: vec![],
            match_pattern: None,
            min_length: None,
            max_length: None,
        }];
        assert!(match_input(&many_ok, &many).is_some());
    }

    #[test]
    fn scattered_subsequence_no_longer_matches() {
        // 任意位置散列子序列已移除：`apsr`（a 词首、p 非词首）不再命中。
        assert!(match_text("AppSearch", "apsr", true, true).is_none());
        // `wcat` 曾是 `WeChat` 的散列误命中，现在应被拒绝。
        assert!(match_text("WeChat", "wcat", true, true).is_none());
    }

    #[test]
    fn word_start_subsequence_still_matches() {
        // 每个查询字符落在词首（也是缩写）：`as` → `App Search`。
        // 单字符词首序列本质上就是缩写，故归入 WordAcronym 档。
        let found = match_text("App Search", "as", true, true).expect("词首子序列应命中");
        assert_eq!(found.tier, MatchTier::WordAcronym);
    }

    #[test]
    fn word_subsequence_range_helper() {
        // 底层词首子序列工具仍可用（多字符词首匹配）。
        assert!(word_subsequence_range("app search", "as").is_some());
        assert!(word_subsequence_range("app search", "aap").is_none());
    }

    #[test]
    fn prefix_beats_scattered_subsequence() {
        let found = match_text("AppSearch", "app", true, true).expect("应命中");
        assert_eq!(found.tier, MatchTier::PrefixLiteral);
    }

    #[test]
    fn subsequence_requires_order() {
        assert!(match_text("AppSearch", "rsap", true, true).is_none());
    }

    #[test]
    fn word_acronym_matches_camel_and_space() {
        // WeChat → wc
        let found = match_text("WeChat", "wc", true, true).expect("驼峰缩写应命中");
        assert_eq!(found.tier, MatchTier::WordAcronym);
        // WPS Office → wo
        let found = match_text("WPS Office", "wo", true, true).expect("空格分词缩写应命中");
        assert_eq!(found.tier, MatchTier::WordAcronym);
        // web_search → ws
        let found = match_text("web_search", "ws", true, true).expect("下划线分词缩写应命中");
        assert_eq!(found.tier, MatchTier::WordAcronym);
    }

    #[test]
    fn word_acronym_rejects_non_prefix() {
        // wcat 不是词首缩写
        assert!(match_text("WeChat", "wcat", true, true).is_none());
        // 单段词无缩写
        assert!(match_text("Firefox", "ff", true, true).is_none());
    }

    #[test]
    fn word_acronym_helper_extraction() {
        assert_eq!(word_acronym("WeChat").as_deref(), Some("wc"));
        assert_eq!(word_acronym("WPS Office").as_deref(), Some("wo"));
        assert_eq!(word_acronym("web_search").as_deref(), Some("ws"));
        assert_eq!(word_acronym("Firefox"), None);
        assert_eq!(word_acronym("网页搜索"), None);
    }

    #[test]
    fn expand_underscore_splits_ascii_words() {
        let mut got = expand_underscore_words("web_search");
        got.sort();
        assert_eq!(got, vec!["search", "web", "web_search"]);
    }

    #[test]
    fn expand_underscore_keeps_chinese_intact() {
        assert_eq!(expand_underscore_words("网页搜索"), vec!["网页搜索"]);
    }

    #[test]
    fn expand_underscore_keeps_plain_word() {
        assert_eq!(expand_underscore_words("search"), vec!["search"]);
    }

    #[test]
    fn keywords_hit_matches_subword_of_underscore_token() {
        let candidates = ["web_search"];
        assert!(keywords_hit(&candidates, "search"));
        assert!(keywords_hit(&candidates, "web"));
        assert!(!keywords_hit(&candidates, "zzz"));
    }

    fn test_plugin(name: &str, keywords: Vec<&str>) -> PluginManifest {
        PluginManifest {
            id: "demo.plugin".into(),
            name: name.into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: flick_domain::PluginKind::BuiltInRust,
            keywords: keywords.into_iter().map(String::from).collect(),
            icon: None,
            profile: flick_domain::PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
            startup: PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    #[test]
    fn plugin_keyword_match_yields_plugin_keyword_entry() {
        let mut d = descriptor("运行命令", &["cmd"]);
        d.input_matchers = vec![InputMatcher::Over {
            label: "命令".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        let plugin = test_plugin("Web 工具", vec!["web"]);
        let entry = match_input_with_plugin(&d, Some(&plugin), &context("web")).unwrap();
        assert_eq!(entry.kind, EntryKind::PluginKeyword);
        assert_eq!(entry.label, "运行命令"); // label 用动作标题
    }

    #[test]
    fn plugin_name_matches_via_underscore_split() {
        let mut d = descriptor("运行命令", &["cmd"]);
        d.input_matchers = vec![InputMatcher::Over {
            label: "命令".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        let plugin = test_plugin("host_info", vec![]);
        let entry = match_input_with_plugin(&d, Some(&plugin), &context("info")).unwrap();
        assert_eq!(entry.kind, EntryKind::PluginKeyword);
    }

    #[test]
    fn own_keyword_wins_over_plugin_keyword() {
        let mut d = descriptor("运行命令", &["gg"]);
        d.input_matchers = vec![];
        let plugin = test_plugin("Google 套件", vec!["gg"]);
        let entry = match_input_with_plugin(&d, Some(&plugin), &context("gg")).unwrap();
        assert_eq!(entry.kind, EntryKind::Keyword);
    }

    #[test]
    fn plugin_keyword_precedes_matcher() {
        let mut d = descriptor("运行命令", &["cmd"]);
        d.input_matchers = vec![InputMatcher::Over {
            label: "命令".into(),
            exclude: None,
            min_length: None,
            max_length: None,
        }];
        let plugin = test_plugin("Web 工具", vec!["web"]);
        // "web" 既像插件关键词又像任意文本。插件关键词优先于 matcher（判定顺序 ②>③）。
        let entry = match_input_with_plugin(&d, Some(&plugin), &context("web")).unwrap();
        assert_eq!(entry.kind, EntryKind::PluginKeyword);
    }

    #[test]
    fn no_plugin_none_behaves_like_match_input() {
        let d = descriptor("运行命令", &["cmd"]);
        assert_eq!(
            match_input_with_plugin(&d, None, &context("cmd")),
            match_input(&d, &context("cmd"))
        );
    }
}
