//! 搜索结果布局的纯函数：分组、列数、块高度与视口上限。
//!
//! 本模块不接触 gpui 元素，只做可单测的几何与分组计算；
//! `app.rs` 用它算窗口高度，`view.rs` 用它决定网格列数。

use std::collections::HashMap;

use flick_domain::{ResultSectionKind, SearchResult, SearchResultView};

use crate::theme::Metrics;

/// 小节 tag（标题）行高度。
pub const SECTION_HEADER_HEIGHT: f32 = 24.0;
/// 小节标题与内容块之间的间距，也是相邻小节之间的间距。
pub const SECTION_GAP: f32 = 8.0;
/// 搜索网格方块的最小边长；实际边长由 `grid_tile_size` 按面板宽度均分。
pub const GRID_TILE_MIN_SIZE: f32 = 56.0;
/// 搜索结果每行最多展示的方块数。
///
/// 方块内改为「图标 + 两行文字」三层后，10 列会让图标显得拥挤，
/// 因此上限收敛到 8 列，把更大的宽度留给应用图标与文字。
pub const MAX_GRID_COLUMNS: usize = 8;
/// 面板底边距屏幕底部的最小安全距离。
pub const SEARCH_BOTTOM_SAFE: f32 = 24.0;
/// 「搜索结果」小节标题（关键词命中结果）。
pub const SEARCH_SECTION_TITLE: &str = "搜索结果";
/// 「匹配结果」小节标题（输入类型命中结果）。
pub const MATCH_SECTION_TITLE: &str = "匹配结果";
/// 「最近使用」的固定小节标题。
pub const RECENT_SECTION_TITLE: &str = "最近使用";

/// 小节身份：搜索结果段 / 匹配结果段 / 某个 Provider。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionKey {
    /// 搜索结果段（关键词命中的结果，单一网格小节）。
    Search,
    /// 匹配结果段（输入类型命中的结果，单一网格小节）。
    Match,
    /// 某个 SearchProvider 的结果（按 Provider 标题分节，主要用于 List 结果）。
    Provider(String),
}

/// 一个渲染小节。
#[derive(Debug, Clone, PartialEq)]
pub struct ResultSection {
    /// 小节身份。
    pub key: SectionKey,
    /// 小节 tag 文本。
    pub title: String,
    /// 小节展示模式。
    pub view: SearchResultView,
    /// 小节内结果；顺序保持调用方传入顺序。
    pub items: Vec<SearchResult>,
    /// 每个结果在原始 `routes` 中的下标，用于点击/选择时回指真实候选。
    ///
    /// 小节会按“普通结果在前、Provider 在后”重排，不能再用小节内偏移
    /// 直接索引 `routes`；这里保留原始下标避免点到别的结果。
    pub positions: Vec<usize>,
}

/// 把结果切成小节，顺序固定为：
///
/// 1. **搜索结果**（Grid）：关键词命中（`group_kind == Keyword`）的结果，合成单一小节。
/// 2. **匹配结果**（Grid）：其余输入类型命中结果，合成单一小节，不再按来源标题拆分。
/// 3. **列表结果**（List）：来自 List Provider 的结果，一律按 Provider 标题分小节，
///    排在最后（不分「搜索结果/匹配结果」，也不看是否命中关键词）。
///
/// 分段判定统一走 [`SearchResult::section`]，与排序/选中口径一致。
/// 调用方必须先保证 `items` 已是展示顺序。
pub fn build_result_sections(items: &[SearchResult]) -> Vec<ResultSection> {
    let mut search: Vec<(usize, SearchResult)> = Vec::new();
    let mut matched: Vec<(usize, SearchResult)> = Vec::new();
    // List Provider 结果：按 provider id 分小节（key = provider id）。
    let mut list_sections: Vec<ResultSection> = Vec::new();
    let mut list_index: HashMap<String, usize> = HashMap::new();

    for (position, item) in items.iter().enumerate() {
        match item.section() {
            ResultSectionKind::Search => search.push((position, item.clone())),
            ResultSectionKind::Match => matched.push((position, item.clone())),
            ResultSectionKind::List => {
                // List 段只应来自带来源的 Provider；无来源的 List 兜底到「匹配结果」。
                if let Some(source) = item.source.as_ref() {
                    let key = source.provider_id.clone();
                    let title = source_title(source);
                    push_into_section(
                        &mut list_sections,
                        &mut list_index,
                        &key,
                        &title,
                        SearchResultView::List,
                        item,
                        position,
                    );
                } else {
                    matched.push((position, item.clone()));
                }
            }
        }
    }

    let mut sections = Vec::new();
    if !search.is_empty() {
        let (positions, items) = search.into_iter().unzip();
        sections.push(ResultSection {
            key: SectionKey::Search,
            title: SEARCH_SECTION_TITLE.to_string(),
            view: SearchResultView::Grid,
            items,
            positions,
        });
    }
    if !matched.is_empty() {
        let (positions, items) = matched.into_iter().unzip();
        sections.push(ResultSection {
            key: SectionKey::Match,
            title: MATCH_SECTION_TITLE.to_string(),
            view: SearchResultView::Grid,
            items,
            positions,
        });
    }
    sections.extend(list_sections);
    sections
}

/// Provider 小节标题：优先 title，退而 provider id，最后回落到通用标题。
fn source_title(source: &flick_domain::SearchSource) -> String {
    if !source.title.is_empty() {
        source.title.clone()
    } else if !source.provider_id.is_empty() {
        source.provider_id.clone()
    } else {
        SEARCH_SECTION_TITLE.to_string()
    }
}

/// 按 key（标题）把结果追加进对应小节；首次出现时新建小节。
fn push_into_section(
    sections: &mut Vec<ResultSection>,
    index: &mut HashMap<String, usize>,
    key: &str,
    title: &str,
    view: SearchResultView,
    item: &SearchResult,
    position: usize,
) {
    if let Some(&at) = index.get(key) {
        sections[at].items.push(item.clone());
        sections[at].positions.push(position);
    } else {
        index.insert(key.to_string(), sections.len());
        sections.push(ResultSection {
            key: SectionKey::Provider(key.to_string()),
            title: title.to_string(),
            view,
            items: vec![item.clone()],
            positions: vec![position],
        });
    }
}

/// 每行可放多少个方块（按内容宽度与行间距计算，最多 8 列，至少 1 列）。
///
/// 8 列上限在宽屏下保持图标与两行文字的呼吸感；方块实际边长由
/// [`grid_tile_size`] 反算，保证左右边距严格相等。
pub fn tile_columns(metrics: &Metrics) -> usize {
    let usable = (metrics.width - 2.0 * metrics.padding_h).max(0.0);
    let stride = GRID_TILE_MIN_SIZE + metrics.row_gap;
    if stride <= 0.0 {
        return 1;
    }
    (((usable + metrics.row_gap) / stride).floor() as usize).clamp(1, MAX_GRID_COLUMNS)
}

/// 网格的列间距：固定使用 `Metrics::row_gap`（默认 12px）。
///
/// 为了让所有列在面板宽度内严格等距，方块边长由 [`grid_tile_size`]
/// 反算，而不是继续固定为 56px。
pub fn grid_column_gap(metrics: &Metrics, _columns: usize) -> f32 {
    metrics.row_gap
}

/// 网格方块的实际边长：在固定列间距下，把内容宽度均分给各列。
///
/// 默认 800 宽、左右各 12 内边距、8 列、列间距 12px 时：
/// `(800 - 24 - 7 * 12) / 8 = 86.5`，方块保持 86.5×86.5。
pub fn grid_tile_size(metrics: &Metrics, columns: usize) -> f32 {
    let columns = columns.max(1);
    let usable = (metrics.width - 2.0 * metrics.padding_h).max(0.0);
    let gaps = (columns - 1) as f32 * metrics.row_gap;
    ((usable - gaps) / columns as f32).max(GRID_TILE_MIN_SIZE)
}

/// 给定条目数与列数，计算网格行数。
pub fn grid_rows(item_count: usize, columns: usize) -> usize {
    let columns = columns.max(1);
    item_count.div_ceil(columns)
}

/// 网格块高度：行数 × 网格方块边长 + 行间间距。
pub fn grid_block_height(rows: usize, metrics: &Metrics) -> f32 {
    if rows == 0 {
        0.0
    } else {
        let tile = grid_tile_size(metrics, tile_columns(metrics));
        rows as f32 * tile + (rows - 1) as f32 * metrics.row_gap
    }
}

/// 列表块高度：条目数 × 行高 + 行间间距。
pub fn list_block_height(item_count: usize, metrics: &Metrics) -> f32 {
    if item_count == 0 {
        0.0
    } else {
        item_count as f32 * metrics.row_height + (item_count - 1) as f32 * metrics.row_gap
    }
}

/// 单个小节的完整高度：tag 行 + 间距 + 内容块。
fn section_height(section: &ResultSection, metrics: &Metrics) -> f32 {
    let block = match section.view {
        SearchResultView::Grid => {
            let columns = tile_columns(metrics);
            grid_block_height(grid_rows(section.items.len(), columns), metrics)
        }
        SearchResultView::List => list_block_height(section.items.len(), metrics),
    };
    SECTION_HEADER_HEIGHT + SECTION_GAP + block
}

/// 所有小节的合计高度（含小节之间的间距）。
pub fn sections_height(sections: &[ResultSection], metrics: &Metrics) -> f32 {
    if sections.is_empty() {
        return 0.0;
    }
    let mut total: f32 = sections
        .iter()
        .map(|section| section_height(section, metrics))
        .sum();
    total += (sections.len() - 1) as f32 * SECTION_GAP;
    total
}

/// 「最近使用」方块边长：与搜索结果方格保持一致，避免两个区域大小不一。
pub fn recent_tile_size(metrics: &Metrics) -> f32 {
    grid_tile_size(metrics, tile_columns(metrics))
}

/// 「最近使用」小节高度：tag 行 + 间距 + 最近使用方块行。
pub fn recent_section_height(item_count: usize, metrics: &Metrics) -> f32 {
    if item_count == 0 {
        return 0.0;
    }
    // 最近使用始终是单行横向滚动，不会像搜索结果那样按列换行。
    SECTION_HEADER_HEIGHT + SECTION_GAP + recent_tile_size(metrics)
}

/// 搜索视图可达的最大总高度（含输入框）：视口高减去顶部偏移与底部安全距离。
pub fn search_max_height(viewport_height: f32) -> f32 {
    (viewport_height - crate::PANEL_TOP_MARGIN - SEARCH_BOTTOM_SAFE).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desired_size;
    use crate::panel::tests::state;
    use flick_domain::{ActionId, ResultGroupKind, RouteItem, SearchSource};

    fn item(id: &str, source: Option<(&str, &str, SearchResultView)>) -> SearchResult {
        SearchResult {
            id: id.to_string(),
            title: id.to_string(),
            subtitle: None,
            icon: None,
            score: 1.0,
            entry: flick_domain::Entry::action(ActionId::from_static("demo.action.v1.run")),
            group: None,
            highlight: None,
            facet: None,
            source: source.map(|(provider_id, title, view)| SearchSource {
                provider_id: provider_id.to_string(),
                title: title.to_string(),
                view,
            }),
            group_kind: ResultGroupKind::InputType,
        }
    }

    fn result_kind(id: &str, kind: ResultGroupKind) -> SearchResult {
        let mut r = item(id, None);
        r.group_kind = kind;
        r
    }

    #[test]
    fn splits_actions_into_search_and_match_sections() {
        let sections = build_result_sections(&[
            result_kind("k1", ResultGroupKind::Keyword),
            result_kind("t1", ResultGroupKind::InputType),
            result_kind("k2", ResultGroupKind::Keyword),
        ]);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].title, SEARCH_SECTION_TITLE);
        assert_eq!(
            sections[0]
                .items
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            vec!["k1", "k2"]
        );
        assert_eq!(sections[1].title, MATCH_SECTION_TITLE);
        assert_eq!(
            sections[1]
                .items
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            vec!["t1"]
        );
    }

    /// 带 Grid 来源（如「搜索引擎」「应用」Provider）但命中关键词的行，必须归入「搜索结果」，
    /// 不再被来源分组拆成独立小节。
    #[test]
    fn sourced_keyword_row_goes_to_search_section_not_provider() {
        let mut engine = item("google", Some(("web.engine", "搜索引擎", SearchResultView::Grid)));
        engine.group_kind = ResultGroupKind::Keyword;
        let sections = build_result_sections(&[engine]);
        assert_eq!(sections.len(), 1, "关键词来源行应只有一个搜索结果段");
        assert_eq!(sections[0].title, SEARCH_SECTION_TITLE);
        assert_eq!(sections[0].items.len(), 1);
        assert_eq!(sections[0].items[0].id, "google");
    }

    /// Grid 来源行与普通动作同归「搜索结果/匹配结果」两类，不再按 Provider 分小节；
    /// List 来源行仍按 Provider 标题分小节。这里 Grid 来源行（非关键词）现归「搜索结果」，
    /// 因为它们本质是「搜索来源命中的数据」。
    #[test]
    fn grid_sources_merge_into_search_list_split_by_provider() {
        let grid_app = item("g1", Some(("apps", "应用", SearchResultView::Grid)));
        let grid_files = item("g2", Some(("filesgrid", "文件", SearchResultView::Grid)));
        let list = item("l1", Some(("recent", "最近", SearchResultView::List)));
        let sections = build_result_sections(&[grid_app, grid_files, list]);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].key, SectionKey::Search);
        assert_eq!(sections[0].view, SearchResultView::Grid);
        assert_eq!(
            sections[0].items.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["g1", "g2"],
            "Grid 来源应合并进同一「搜索结果」小节"
        );
        assert_eq!(sections[1].title, "最近");
        assert_eq!(sections[1].view, SearchResultView::List);
    }

    #[test]
    fn plain_results_become_match_section() {
        let sections = build_result_sections(&[item("a", None), item("b", None)]);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, MATCH_SECTION_TITLE);
        assert_eq!(sections[0].view, SearchResultView::Grid);
        assert_eq!(sections[0].items.len(), 2);
        assert_eq!(sections[0].positions, vec![0, 1]);
    }

    /// 小节重排后必须保留每个结果在原始 routes 中的下标，
    /// 否则点击/选择会落到别的候选上。
    #[test]
    fn sections_keep_original_route_positions_after_reordering() {
        let sections = build_result_sections(&[
            item("apps1", Some(("apps", "应用", SearchResultView::List))),
            item("action1", None),
            item("apps2", Some(("apps", "应用", SearchResultView::List))),
            item("action2", None),
        ]);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].key, SectionKey::Match);
        assert_eq!(sections[0].positions, vec![1, 3]);
        assert_eq!(sections[1].key, SectionKey::Provider("apps".into()));
        assert_eq!(sections[1].positions, vec![0, 2]);
    }

    #[test]
    fn provider_results_group_by_provider_and_keep_first_seen_order() {
        let sections = build_result_sections(&[
            item("a", None),
            item("apps1", Some(("apps", "应用", SearchResultView::List))),
            item(
                "files1",
                Some(("files", "文件搜索", SearchResultView::List)),
            ),
            item("apps2", Some(("apps", "应用", SearchResultView::List))),
        ]);
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].key, SectionKey::Match);
        assert_eq!(sections[1].key, SectionKey::Provider("apps".into()));
        assert_eq!(sections[1].items.len(), 2);
        assert_eq!(sections[2].key, SectionKey::Provider("files".into()));
        assert_eq!(sections[2].title, "文件搜索");
        assert_eq!(sections[2].view, SearchResultView::List);
    }

    #[test]
    fn list_results_descend_below_all_grids_regardless_of_source() {
        let sections = build_result_sections(&[
            item("files1", Some(("files", "文件", SearchResultView::List))),
            result_kind("k1", ResultGroupKind::Keyword),
            item("apps1", Some(("apps", "应用", SearchResultView::Grid))),
            item("files2", Some(("files", "文件", SearchResultView::List))),
            item("act", None),
        ]);
        // 顺序：搜索结果(关键词 + Grid 来源) → 匹配结果(普通动作) → List(文件)
        assert_eq!(sections[0].key, SectionKey::Search);
        assert_eq!(
            sections[0].items.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["k1", "apps1"],
            "关键词行与 Grid 来源行同进「搜索结果」"
        );
        assert_eq!(sections[1].key, SectionKey::Match);
        assert_eq!(
            sections[1].items.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["act"],
            "普通动作进「匹配结果」"
        );
        assert_eq!(sections[2].key, SectionKey::Provider("files".into()));
        assert_eq!(sections[2].view, SearchResultView::List);
        assert_eq!(sections[2].items.len(), 2, "list 结果应合并成一个小节");
        // 原始位置正确回指
        assert_eq!(sections[2].positions, vec![0, 3]);
    }

    #[test]
    fn empty_provider_title_falls_back_to_provider_id() {
        let sections = build_result_sections(&[item(
            "x",
            Some(("demo.provider", "", SearchResultView::List)),
        )]);
        assert_eq!(sections[0].title, "demo.provider");
    }

    #[test]
    fn columns_fit_content_width_with_gap() {
        let metrics = Metrics::default();
        assert_eq!(tile_columns(&metrics), MAX_GRID_COLUMNS);
        assert_eq!(grid_rows(23, MAX_GRID_COLUMNS), 3);
        assert_eq!(grid_rows(0, MAX_GRID_COLUMNS), 0);
    }

    #[test]
    fn eight_columns_span_exact_width_with_equal_side_margins() {
        let metrics = Metrics::default();
        let columns = tile_columns(&metrics);
        let gap = grid_column_gap(&metrics, columns);
        assert_eq!(columns, MAX_GRID_COLUMNS);
        assert_eq!(gap, 12.0);
        assert!((grid_tile_size(&metrics, columns) - 86.5).abs() < 0.001);
        let span = 2.0 * metrics.padding_h
            + columns as f32 * grid_tile_size(&metrics, columns)
            + (columns - 1) as f32 * gap;
        assert!((span - metrics.width).abs() < 0.001);
    }

    #[test]
    fn narrower_width_keeps_grid_edges_symmetric() {
        let metrics = Metrics {
            width: 500.0,
            ..Metrics::default()
        };
        let columns = tile_columns(&metrics);
        assert!(columns < MAX_GRID_COLUMNS);
        let gap = grid_column_gap(&metrics, columns);
        let span = 2.0 * metrics.padding_h
            + columns as f32 * grid_tile_size(&metrics, columns)
            + (columns - 1) as f32 * gap;
        assert!((span - metrics.width).abs() < 0.001);
    }

    #[test]
    fn block_heights_use_tile_size_and_gap() {
        let metrics = Metrics::default();
        let expected_grid = 2.0 * grid_tile_size(&metrics, MAX_GRID_COLUMNS) + metrics.row_gap;
        assert!((grid_block_height(2, &metrics) - expected_grid).abs() < 0.001);
        assert!(
            (recent_tile_size(&metrics) - grid_tile_size(&metrics, tile_columns(&metrics))).abs()
                < 0.001
        );
        assert_eq!(list_block_height(2, &metrics), 124.0);
        assert!(
            (recent_section_height(1, &metrics)
                - (SECTION_HEADER_HEIGHT + SECTION_GAP + recent_tile_size(&metrics)))
            .abs()
                < 0.001
        );
    }

    #[test]
    fn sections_height_adds_header_gap_and_between_gap() {
        let metrics = Metrics::default();
        let sections = build_result_sections(&[
            item("a", None),
            item("f", Some(("files", "文件", SearchResultView::List))),
        ]);
        // 第一节是 Grid（方块 86.5），第二节是 List（1 行 56），再加小节间距 8。
        let expected = (24.0 + 8.0 + grid_tile_size(&metrics, MAX_GRID_COLUMNS))
            + (24.0 + 8.0 + metrics.row_height)
            + 8.0;
        assert!((sections_height(&sections, &metrics) - expected).abs() < 0.001);
    }

    #[test]
    fn search_max_height_reserves_top_margin_and_bottom_safe_area() {
        assert_eq!(search_max_height(1000.0), 676.0);
        assert_eq!(search_max_height(200.0), 0.0);
    }

    #[test]
    fn recent_section_adds_one_tile_row_with_header() {
        let mut s = state();
        s.recent = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action.v1.run"),
            title: "Demo".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            item_id: None,
            handle: None,
            used_at_secs: 1,
        }];
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        // 输入 64 + 「最近使用」tag(24) + 间距(8) + 方块行(86.5) + 底部内边距(12) + 底栏(28)
        assert_eq!(
            h,
            m.input_height
                + 24.0
                + 8.0
                + recent_tile_size(&m)
                + m.padding_bottom
                + m.padding_h
                + m.footer_height
        );
    }

    #[test]
    fn only_recent_keeps_bottom_padding() {
        let mut s = state();
        s.recent = vec![flick_domain::RecentEntry {
            action_id: ActionId::from_static("demo.action.v1.run"),
            title: "Demo".into(),
            plugin_id: "demo.plugin".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            item_id: None,
            handle: None,
            used_at_secs: 1,
        }];
        let m = Metrics::default();
        let (_, h) = desired_size(&s, &m);
        assert_eq!(
            h,
            m.input_height
                + recent_section_height(1, &m)
                + m.padding_bottom
                + m.padding_h
                + m.footer_height
        );
    }

    #[test]
    fn results_are_laid_out_as_grid_rows() {
        let mut s = state();
        s.panel.routes = (0..23)
            .map(|i| {
                flick_search::project_route_item(&RouteItem::action(
                    ActionId::new(format!("a{i}")).unwrap(),
                    format!("T{i}"),
                    1.0,
                ))
            })
            .collect();
        let metrics = Metrics::default();
        let (_, h) = desired_size(&s, &metrics);
        // 23 条按最多 8 列排成 3 行；方块边长按 800 宽与 12px 列间距反算为 86.5。
        let columns = MAX_GRID_COLUMNS;
        let tile = grid_tile_size(&metrics, columns);
        let expected =
            metrics.input_height
                + 8.0
                + 32.0
                + (3.0 * tile + 2.0 * metrics.row_gap)
                + 12.0
                + metrics.padding_h
                + metrics.footer_height;
        assert!((h - expected).abs() < 0.001);
    }
}
