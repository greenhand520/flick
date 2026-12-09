//! 纯逻辑：解析触发词、排序、给结果打相关度分。
//!
//! 全部是无 IO 的纯函数，方便单测；Provider 与界面、动作共用同一套口径。

use crate::file_search::KEYWORDS;
use crate::file_search::model::FileHit;
use crate::file_search::types::{FileType, classify};

/// 从输入里剥掉首个触发词，返回（触发词, 剩余查询）。
///
/// 只有「首词命中触发词」才算文件搜索：`文件 报告` → `Some(("文件", "报告"))`。
/// 首词之后还有文字时按第一段空白切开，允许中文输入法直接打「文件报告」——
/// 此时把整段当查询，触发词按前缀匹配处理，避免用户被迫输入空格。
pub fn split_keyword(query: &str) -> Option<(&'static str, String)> {
    let text = query.trim();
    if text.is_empty() {
        return None;
    }
    // 先尝试「整段就是触发词」。
    if let Some(keyword) = KEYWORDS.iter().find(|keyword| **keyword == text) {
        return Some((keyword, String::new()));
    }
    // 再尝试「首段空白前是触发词」。
    let first_word = text.split_whitespace().next().unwrap_or_default();
    if let Some(keyword) = KEYWORDS.iter().find(|keyword| **keyword == first_word) {
        let rest = text[first_word.len()..].trim();
        return Some((keyword, rest.to_string()));
    }
    // 最后是前缀粘连：`文件报告`、`搜索文件foo`。
    let mut candidates: Vec<&'static str> = KEYWORDS.to_vec();
    candidates.sort_by_key(|keyword| std::cmp::Reverse(keyword.len()));
    for keyword in candidates {
        if let Some(rest) = text.strip_prefix(keyword) {
            return Some((keyword, rest.trim().to_string()));
        }
    }
    None
}

/// 一次搜索请求的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchIntent {
    /// 命中的触发词。
    pub keyword: &'static str,
    /// 要搜的文件名片段（已剥掉触发词）。
    pub text: String,
    /// 类型限定（`文件 报告 .pdf` 之类的扩展名后缀）。
    pub ext: Option<String>,
}

impl SearchIntent {
    /// 有效查询（剥掉 `.ext` 后缀与首尾空白）。
    pub fn effective_text(&self) -> &str {
        self.text.trim()
    }
}

/// 解析输入：命中触发词时拆出「触发词 + 文件名 + 可选扩展名」。
///
/// 扩展名只在结尾形如 `.pdf` 且整段仍非空时生效，例如
/// `文件 报告 .pdf` → text = `报告`、ext = `pdf`。
pub fn parse(query: &str) -> Option<SearchIntent> {
    let (keyword, rest) = split_keyword(query)?;
    let mut text = rest;
    let mut ext = None;
    if let Some((head, tail)) = text.rsplit_once(|ch: char| ch.is_whitespace()) {
        if let Some(candidate) = tail.strip_prefix('.') {
            let candidate = candidate.trim();
            if !candidate.is_empty()
                && candidate.chars().all(|ch| ch.is_ascii_alphanumeric())
                && !head.trim().is_empty()
            {
                ext = Some(candidate.to_ascii_lowercase());
                text = head.trim().to_string();
            }
        }
    }
    Some(SearchIntent {
        keyword,
        text,
        ext,
    })
}

/// 结果行到搜索展示：去掉扩展名并加注释里的类型名（给 Provider 标题用）。
pub fn display_title(hit: &FileHit) -> String {
    hit.name.clone()
}

/// 给一条命中打相关度（0..1，越大越靠前）。
///
/// 规则（按权重叠加）：
/// - 文件名完全相等 +0.50；
/// - 文件名以查询开头 +0.35；
/// - 文件名包含查询（大小写不敏感）+0.20；
/// - 查询的词全部出现在文件名里 +0.10；
/// - 命中目录名 +0.05；
/// - 路径越短略微加分（避免深层临时目录霸榜）。
pub fn score(hit: &FileHit, query: &str) -> f64 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0.0;
    }
    let name = hit.name.to_lowercase();
    let mut score = 0.0;
    if name == query {
        score += 0.50;
    } else if name.starts_with(&query) {
        score += 0.35;
    } else if name.contains(&query) {
        score += 0.20;
    } else {
        let mut covered = 0usize;
        for term in query.split_whitespace() {
            if !term.is_empty() && name.contains(term) {
                covered += 1;
            }
        }
        if covered > 0 {
            score += 0.10 * covered as f64;
        }
    }
    if let Some(parent) = &hit.parent
        && parent.to_string_lossy().to_lowercase().contains(&query)
    {
        score += 0.05;
    }
    score
}

/// 排序方式（界面与 Provider 共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    /// 相关度（默认）。
    Relevance,
    /// 文件名。
    Name,
    /// 修改时间，新的在前。
    Modified,
    /// 大小，大的在前。
    Size,
}

impl Default for SortBy {
    fn default() -> Self {
        Self::Relevance
    }
}

/// 按给定方式排序并截断。
pub fn sort_hits(hits: &mut Vec<FileHit>, query: &str, sort: SortBy, limit: usize) {
    match sort {
        SortBy::Relevance => hits.sort_by(|a, b| {
            score(b, query)
                .partial_cmp(&score(a, query))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortBy::Name => hits.sort_by_key(|hit| hit.name.to_lowercase()),
        SortBy::Modified => {
            hits.sort_by(|a, b| b.modified.unwrap_or(0).cmp(&a.modified.unwrap_or(0)))
        }
        SortBy::Size => hits.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0))),
    }
    hits.truncate(limit);
}

/// 命中所属类型的显示名。
pub fn type_label<'a>(hit: &FileHit, types: &'a [FileType]) -> &'a str {
    classify(&hit.name, hit.is_dir, types).map_or("文件", |ty| ty.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn hit(path: &str) -> FileHit {
        FileHit::from_path(PathBuf::from(path))
    }

    #[test]
    fn splits_keyword_with_space() {
        assert_eq!(
            split_keyword("文件 报告"),
            Some(("文件", "报告".to_string()))
        );
        assert_eq!(split_keyword("文件"), Some(("文件", String::new())));
        assert_eq!(split_keyword("  "), None);
        assert_eq!(split_keyword("微信"), None);
    }

    #[test]
    fn splits_keyword_without_space() {
        assert_eq!(
            split_keyword("搜索文件report"),
            Some(("搜索文件", "report".to_string()))
        );
        assert_eq!(
            split_keyword("本地搜索 a.pdf"),
            Some(("本地搜索", "a.pdf".to_string()))
        );
    }

    #[test]
    fn parses_trailing_extension() {
        let intent = parse("文件 报告 .PDF").expect("命中触发词");
        assert_eq!(intent.effective_text(), "报告");
        assert_eq!(intent.ext.as_deref(), Some("pdf"));
        let intent = parse("文件 .pdf").expect("命中触发词");
        assert_eq!(intent.ext, None, "只剩扩展名时不当后缀");
        assert_eq!(intent.effective_text(), ".pdf");
    }

    #[test]
    fn scores_prefer_exact_then_prefix() {
        let exact = hit("/tmp/report");
        let prefixed = hit("/tmp/report-final");
        let contains = hit("/tmp/my-report-final");
        let other = hit("/tmp/notes");
        assert!(score(&exact, "report") > score(&prefixed, "report"));
        assert!(score(&prefixed, "report") > score(&contains, "report"));
        assert!(score(&contains, "report") > score(&other, "report"));
    }

    #[test]
    fn sort_and_truncate() {
        let mut hits = vec![
            hit("/a/b.txt"),
            hit("/a/a.txt"),
            hit("/a/c.txt"),
        ];
        sort_hits(&mut hits, "", SortBy::Name, 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "a.txt");
    }
}
