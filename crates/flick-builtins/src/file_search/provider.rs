//! 输入即搜的搜索来源：`文件 报告` / `搜索文件 report.pdf` 直接出文件结果。
//!
//! 只有首词命中触发词（[`KEYWORDS`](super::KEYWORDS)，字面或拼音/首字母）才
//! 接管输入，其它情况一行都不出——文件搜索是「显式触发」的能力，不能和
//! 应用、网页搜索抢普通输入。
//!
//! 结果行绑定 [`OPEN_HIT_ACTION_ID`] 动作与 [`PATH_FIELD`] 路径字段，点一下
//! 就用系统默认程序打开。搜索走后端（进程内与界面共用同一个 [`SharedState`]），
//! 后端不可用时不出结果（界面里会显式提示，不做扫盘降级）。

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use flick_domain::{
    ActionId, ActionInput, ConfigSnapshot, Entry, EntryDisplay, EntryInvocation, InputContext, ResultGroupKind, SearchProvider, SearchProviderDescriptor, SearchResult,
    SearchResultView,
};
use flick_search::Searcher;
use tracing::debug;

use super::action::{OPEN_HIT_ACTION_ID, PATH_FIELD};
use super::backend::{BackendError, FileQuery};
use super::model::FileHit;
use super::query;
use super::types::FileType;
use super::{PLUGIN_ID, SharedState};

/// Provider id。
pub const PROVIDER_ID: &str = "flick.builtin.file_search.files";

/// 单次最多出多少行（面板一屏也就这么多了）。
const MAX_RESULTS: usize = 12;
/// 向后端要的条数（多要一些用来本地过滤/排序后再截断）。
const BACKEND_LIMIT: usize = 40;
/// 后端超时：Provider 有 150ms 的软上限，超时就当没有结果。
const SEARCH_TIMEOUT: Duration = Duration::from_millis(120);

/// 结果行的基础分数（低于应用、高于普通动作）。
const FILE_SCORE: f64 = 0.7;

/// 文件搜索来源。
pub struct FileSearchProvider {
    /// 静态描述。
    descriptor: SearchProviderDescriptor,
    /// 共享搜索器（触发词的拼音/首字母识别）。
    searcher: Searcher,
    /// 进程级共享状态：后端 + 文件类型配置。
    state: SharedState,
}

impl FileSearchProvider {
    /// 构造来源。
    pub fn new(state: SharedState) -> Self {
        Self {
            descriptor: SearchProviderDescriptor {
                id: PROVIDER_ID.into(),
                title: "文件".into(),
                enabled_by_default: true,
                debounce_ms: 0,
                max_results: MAX_RESULTS,
                result_view: SearchResultView::Grid,
            },
            searcher: Searcher::shared(),
            state,
        }
    }

    /// 输入是否归本 Provider（首词命中触发词）。
    pub fn accepts(&self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return false;
        }
        let first_word = query.split_whitespace().next().unwrap_or_default();
        super::KEYWORDS
            .iter()
            .any(|keyword| self.searcher.trigger_matches(keyword, first_word))
    }

    /// 定量：输入里是否有可搜的文件名片段。
    fn file_query(&self, intent: &query::SearchIntent) -> Option<FileQuery> {
        let text = intent.effective_text();
        if text.is_empty() {
            return None;
        }
        // 输入里带了 `.ext` 时把该扩展名当作额外约束（后端据此过滤扩展名）；
        // 不带时只按文件名搜，「用户自定义类型」的归类留给界面与结果行展示。
        let exts = intent.ext.iter().cloned().collect();
        Some(FileQuery {
            text: text.to_string(),
            exts,
            limit: BACKEND_LIMIT,
        })
    }
}

#[async_trait]
impl SearchProvider for FileSearchProvider {
    fn descriptor(&self) -> &SearchProviderDescriptor {
        &self.descriptor
    }

    async fn search(&self, context: &InputContext, _settings: &ConfigSnapshot) -> Vec<SearchResult> {
        let raw = context.raw_text.trim();
        if !self.accepts(raw) {
            return Vec::new();
        }
        let Some(intent) = query::parse(raw) else {
            return Vec::new();
        };
        let types = self.state.types.get().types();
        let Some(file_query) = self.file_query(&intent) else {
            // 只有触发词：不出结果，回车由「文件搜索」动作打开三栏界面。
            return Vec::new();
        };
        let text = file_query.text.clone();
        let backend = match self.state.backend.current() {
            Some(backend) => backend,
            None => match self.state.backend.activate().await {
                Ok(backend) => backend,
                Err(error) => {
                    debug!(%error, "file_search: no backend for provider");
                    return Vec::new();
                }
            },
        };
        let searched = tokio::time::timeout(SEARCH_TIMEOUT, backend.search(&file_query)).await;
        let hits = match searched {
            Ok(Ok(hits)) => hits,
            Ok(Err(error)) => {
                debug!(%error, "file_search: provider search failed");
                return Vec::new();
            }
            Err(_) => {
                debug!("file_search: provider search timed out");
                return Vec::new();
            }
        };
        let mut hits: Vec<FileHit> = hits
            .into_iter()
            .filter(|hit| hit.path.is_some())
            .collect();
        query::sort_hits(&mut hits, &text, query::SortBy::Relevance, MAX_RESULTS);
        hits.iter()
            .enumerate()
            .map(|(index, hit)| row(hit, &text, index, &types))
            .collect()
    }
}

/// 一行结果：点它经「打开文件」动作打开该路径。
fn row(hit: &FileHit, query_text: &str, index: usize, types: &[FileType]) -> SearchResult {
    let path = hit
        .path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let type_name = query::type_label(hit, types);
    let mut subtitle = hit.parent_label();
    if let Some(size) = hit.size.filter(|_| !hit.is_dir) {
        subtitle.push_str(&format!(" · {}", human_size(size)));
    }
    let mut fields = BTreeMap::new();
    fields.insert(PATH_FIELD.to_string(), path.clone());
    fields.insert("type".to_string(), type_name.to_string());
    let mut detail = subtitle.clone();
    detail.push_str(&format!(" · {type_name}"));
    SearchResult {
        id: format!("file:{path}"),
        title: query::display_title(hit),
        subtitle: Some(detail),
        icon: None,
        score: FILE_SCORE - (index as f64) * 0.001,
        entry: Entry::Invocation(EntryInvocation {
            action_id: ActionId::from_static(OPEN_HIT_ACTION_ID),
            item_id: path.clone(),
            input: ActionInput::plain_text(query_text.to_string()).with_fields(fields),
            display: Some(EntryDisplay {
                title: query::display_title(hit),
                subtitle: Some(subtitle),
                icon: None,
                badge: None,
                plugin_id: Some(PLUGIN_ID.to_string()),
                plugin_name: Some("文件搜索".to_string()),
            }),
        }),
        group: None,
        highlight: None,
        facet: None,
        source: Some(flick_domain::SearchSource {
            provider_id: PROVIDER_ID.to_string(),
            title: "文件".to_string(),
            view: SearchResultView::Grid,
        }),
        group_kind: ResultGroupKind::Keyword,
    }
}

/// 字节数的可读形式。
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 后端不可用的提示文字（界面与日志共用）。
pub fn backend_hint(error: &BackendError) -> String {
    format!("没有可用的文件搜索后端：{error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> FileSearchProvider {
        FileSearchProvider::new(super::super::shared_state())
    }

    #[test]
    fn accepts_trigger_words_only() {
        let provider = provider();
        assert!(provider.accepts("文件 报告"));
        assert!(provider.accepts("文件"));
        assert!(provider.accepts("搜索文件"));
        assert!(provider.accepts("wj 报告"), "拼音首字母也算");
        assert!(!provider.accepts("微信"));
        assert!(!provider.accepts(""));
    }

    #[test]
    fn builds_query_with_trailing_extension() {
        let provider = provider();
        let intent = query::parse("文件 报告 .pdf").expect("命中触发词");
        let built = provider.file_query(&intent).expect("有文件名片段");
        assert_eq!(built.text, "报告");
        assert_eq!(built.exts, vec!["pdf".to_string()]);
    }

    #[test]
    fn ignores_keyword_only_input() {
        let provider = provider();
        let intent = query::parse("文件").expect("命中触发词");
        assert!(provider.file_query(&intent).is_none());
    }

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}
