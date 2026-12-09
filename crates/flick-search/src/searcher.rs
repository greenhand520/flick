//! 可复用的搜索器对象：把「文本 → 匹配档位 / 拼音」的纯计算与它的记忆化缓存
//! 收成一个可持有、可注入的句柄，供 `SearchProvider` 实现方与宿主共用。
//!
//! ## 为什么是「对象」而不是继续用全局静态
//!
//! 旧实现的拼音缓存是全局 `OnceLock<Mutex<HashMap>>`（见 `score.rs`）。全局静态
//! 有几个问题：
//!
//! 1. **锁竞争**：多个 Provider 并发查询（`flick-runtime` 用 `JoinSet` 并发 spawn）
//!    时会争同一个 `Mutex`。
//! 2. **缺乏隔离口子**：需要独立缓存/独立生命周期的调用方（测试、按插件隔离）
//!    没有干净的方式表达。
//!
//! 但要注意：拼音是「输入文本 → (全拼, 首字母)」的**纯记忆化**，结果只由文本决定，
//! 与「哪个插件/宿主问的」无关。因此**默认应共享一份**（命中率最高、内存最省），
//! 只在确需隔离时用 [`Searcher::with_private_cache`] 单独持有。
//!
//! 全局只读的 `PinyinData` 仍是一次性常量表，直接复用、不随对象复制。

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use ib_pinyin::pinyin::{PinyinData, PinyinNotation};

use crate::score::MatchTier;

/// 拼音查询长度上限（与 ZTools `MAX_PINYIN_QUERY_LENGTH` 一致）。
const MAX_PINYIN_QUERY_LENGTH: usize = 64;
/// 拼音字符串缓存上限（与 ZTools `TOKEN_CACHE_LIMIT` 一致）。
const PINYIN_CACHE_LIMIT: usize = 5000;

/// 全局只读拼音数据，进程内只建一次。纯常量表，共享无副作用。
fn shared_pinyin_data() -> &'static PinyinData {
    static DATA: OnceLock<PinyinData> = OnceLock::new();
    DATA.get_or_init(|| PinyinData::new(PinyinNotation::Ascii | PinyinNotation::AsciiFirstLetter))
}

/// 文本 → `(全拼, 首字母)` 的记忆化缓存。
///
/// 分两层以便并发下读多写少：
/// - 快照层 `AtomicRef`：命中时无锁克隆 `Arc`，避免每帧拿写锁；
/// - 写入走 `Mutex`：只在未命中计算后插入，冲突概率低。
#[derive(Default)]
struct PinyinCache {
    cache: RwLock<HashMap<String, (String, String)>>,
}

impl PinyinCache {
    fn get(&self, text: &str) -> Option<(String, String)> {
        self.cache.read().ok()?.get(text).cloned()
    }

    fn insert(&self, text: &str, value: (String, String)) {
        if let Ok(mut map) = self.cache.write() {
            if map.len() >= PINYIN_CACHE_LIMIT {
                map.clear();
            }
            map.insert(text.to_string(), value);
        }
    }
}

/// 可复用的搜索器。
///
/// 内部持有不透明的拼音缓存；`PinyinData` 常量表全局共享，不随对象复制。
/// 对 `SearchProvider` 而言，同一个 `Searcher` 可以跨查询复用（缓存命中），
/// 也可以多个 Provider 共享同一个 `Arc<Searcher>`（并发安全）。
pub struct Searcher {
    /// 拼音记忆化缓存。用 `Arc` 让 `with_private_cache` 与共享实例共用同一份类型，
    /// 同时允许克隆句柄时共享缓存。
    pinyin_cache: Arc<PinyinCache>,
}

impl Default for Searcher {
    fn default() -> Self {
        Self::shared()
    }
}

impl Searcher {
    /// 共享缓存：多个 `Searcher` 句柄共用进程内的默认缓存。
    ///
    /// 这是推荐用法——拼音是纯记忆化，共享不影响正确性、还提高命中率。
    pub fn shared() -> Self {
        fn global() -> Arc<PinyinCache> {
            static G: OnceLock<Arc<PinyinCache>> = OnceLock::new();
            G.get_or_init(|| Arc::new(PinyinCache::default())).clone()
        }
        Self {
            pinyin_cache: global(),
        }
    }

    /// 私有缓存：该 `Searcher` 持有独立的拼音缓存，与其它实例互不干扰。
    ///
    /// 仅在确实需要隔离时使用（例如压力测试、按插件独立内存预算）。
    /// 注意每个私有缓存都会重新预热，命中率与内存占用不如共享。
    pub fn with_private_cache() -> Self {
        Self {
            pinyin_cache: Arc::new(PinyinCache::default()),
        }
    }

    /// 克隆一个共享同一个缓存的句柄（廉价，`Arc` 计数 +1）。
    pub fn clone_handle(&self) -> Self {
        Self {
            pinyin_cache: Arc::clone(&self.pinyin_cache),
        }
    }

    /// 文本 → 拼音 `(全拼, 首字母)`；受缓存加速。
    pub fn pinyin_of(&self, text: &str) -> (String, String) {
        if let Some(found) = self.pinyin_cache.get(text) {
            return found;
        }
        let computed = compute_pinyin(text);
        self.pinyin_cache.insert(text, computed.clone());
        computed
    }

    /// 拼音匹配：返回命中档位，不返回高亮区间（拼音命中不映射回原文区间）。
    pub(crate) fn match_pinyin(&self, text: &str, query: &str) -> Option<MatchTier> {
        if query.is_empty() || text.is_ascii() {
            return None;
        }
        if query.chars().count() > MAX_PINYIN_QUERY_LENGTH
            || !query.chars().all(|ch| ch.is_ascii_alphanumeric())
        {
            return None;
        }
        let (full, initials) = self.pinyin_of(text);
        if full.is_empty() {
            return None;
        }
        let query_len = query.chars().count();
        if full == query {
            return Some(MatchTier::ExactPinyin);
        }
        if query_len >= 2 && initials == query {
            return Some(MatchTier::ShortAcronymExact);
        }
        if query_len >= 2 && (full.starts_with(query) || initials.starts_with(query)) {
            return Some(MatchTier::PrefixPinyin);
        }
        None
    }

    /// 对一组候选文本字段命中查询，返回最高档位（数值越高越优先）。
    ///
    /// 这是给 `SearchProvider` 的入口：把「应用名 + 关键词」「引擎名 + 触发词」
    /// 等一组字段传进来，得到与宿主 Action 搜索一致的档位排序依据。
    /// 字面 / 拼音 / 子序列口径复用 [`crate::score::match_text`]。
    pub fn score_fields<'a, I>(&self, fields: I, query: &str) -> Option<MatchTier>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let allow_inner = !(query.chars().count() == 1 && query.is_ascii());
        let allow_subsequence =
            query.chars().count() >= 2 && query.chars().all(|ch| ch.is_ascii_alphanumeric());

        let mut best: Option<MatchTier> = None;
        for field in fields {
            if let Some(tier) = crate::score::match_text_tier(
                field,
                query,
                allow_inner,
                allow_subsequence,
            ) {
                best = Some(match best {
                    Some(current) if current >= tier => current,
                    _ => tier,
                });
            }
        }
        best
    }

    /// 是否任一字段命中查询（字面 / 拼音 / 子序列）。`score_fields(..).is_some()` 的便捷形式。
    pub fn any_field_matches<'a, I>(&self, fields: I, query: &str) -> bool
    where
        I: IntoIterator<Item = &'a str>,
    {
        self.score_fields(fields, query).is_some()
    }

    /// 查询的第一个词是否命中给定触发词（字面或拼音/首字母）。
    ///
    /// 只比较第一个词，避免 `duck` 触发词在 `duckduckgo` 这类长查询里误命中。
    pub fn trigger_matches(&self, trigger: &str, query: &str) -> bool {
        let trigger = trigger.trim();
        let first_word = query.split_whitespace().next().unwrap_or("");
        if trigger.is_empty() || first_word.is_empty() {
            return false;
        }
        if trigger.eq_ignore_ascii_case(first_word) {
            return true;
        }
        self.score_fields(std::iter::once(trigger), first_word)
            .is_some()
    }
}

/// 计算文本的全拼串与首字母串；ASCII 字母数字按原字符参与，标点忽略。
fn compute_pinyin(text: &str) -> (String, String) {
    let data = shared_pinyin_data();
    let mut full = String::new();
    let mut initials = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            let lower = ch.to_ascii_lowercase();
            full.push(lower);
            initials.push(lower);
        } else if let Some(pinyin) = data.get_pinyins(ch).next()
            && let Some(ascii) = pinyin.notation(PinyinNotation::Ascii)
        {
            full.push_str(ascii);
            if let Some(first) = ascii.chars().next() {
                initials.push(first);
            }
        }
    }
    (full, initials)
}

/// 进程内共享的默认搜索器，供仍按自由函数调用的旧代码复用同一份缓存。
pub(crate) fn default_searcher() -> &'static Searcher {
    static DEFAULT: OnceLock<Searcher> = OnceLock::new();
    DEFAULT.get_or_init(Searcher::shared)
}

/// 供 `score.rs` 测试与内部复用的无缓存拼音计算入口。
#[cfg(test)]
pub(crate) fn compute_pinyin_uncached(text: &str) -> (String, String) {
    compute_pinyin(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_fields_picks_best_tier_across_fields() {
        let s = Searcher::shared();
        // 精确命中优先于前缀命中。
        let tier = s
            .score_fields(["Echo Server", "Echo"], "echo")
            .expect("应命中");
        assert_eq!(tier, MatchTier::ExactLiteral);
    }

    #[test]
    fn any_field_matches_substring_and_pinyin() {
        let s = Searcher::shared();
        assert!(s.any_field_matches(["火狐浏览器"], "hhllq"));
        assert!(s.any_field_matches(["Firefox"], "fire"));
        assert!(!s.any_field_matches(["Firefox"], "zzz"));
    }

    #[test]
    fn trigger_matches_only_first_word() {
        let s = Searcher::shared();
        assert!(s.trigger_matches("duck", "duck rust"));
        assert!(!s.trigger_matches("duck", "duckduckgo"));
        // 中文触发词的拼音全拼与首字母。
        assert!(s.trigger_matches("谷歌", "gu"));
        assert!(s.trigger_matches("谷歌", "gg"));
    }

    #[test]
    fn private_cache_is_isolated_but_computes_same_values() {
        let a = Searcher::with_private_cache();
        let b = Searcher::with_private_cache();
        assert_eq!(a.pinyin_of("火狐浏览器"), ("huohuliulanqi".into(), "hhllq".into()));
        assert_eq!(a.pinyin_of("火狐浏览器"), b.pinyin_of("火狐浏览器"));
    }
}
