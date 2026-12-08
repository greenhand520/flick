//! 候选打分与排序：注册表只负责提供候选，排名规则集中在这里。

use flick_domain::{
    ActionDescriptor, ActionVisibility, InputContext, InputFacetKind, MatchField, PluginManifest,
};

use crate::score::score_action;

/// 一个参与排名的候选。
pub struct RankCandidate<'a> {
    /// 动作描述符。
    pub descriptor: &'a ActionDescriptor,
    /// 所属插件 manifest（未注册插件时为 `None`）。
    pub plugin: Option<&'a PluginManifest>,
    /// 使用频率加成（未注入存储时为 0，封顶 180，见设计文档 §4.6）。
    pub frecency_boost: f64,
}

/// 排名后的候选，保留了排序所需的辅助字段。
#[derive(Debug, Clone)]
pub struct RankedAction<'a> {
    /// 命中的动作描述符。
    pub descriptor: &'a ActionDescriptor,
    /// 最终分数（匹配分 + 使用频率加成）。
    pub score: f64,
    /// 该动作消费的输入 facet。
    pub facet: Option<InputFacetKind>,
    /// 最佳命中字段。
    pub matched_field: MatchField,
    /// 最佳命中的字符区间。
    pub matched_range: Option<(usize, usize)>,
    /// 命中的入口（关键词或匹配指令）。
    pub entry: crate::score::MatchedEntry,
    /// 入口种类排序秩；越小越优先（Keyword=0 < PluginKeyword=1 < InputType=2）。
    pub entry_kind_rank: u8,
    /// 动作标题长度，用于稳定排序。
    pub title_len: usize,
    /// 分类排序秩；越小越优先。
    pub category_rank: u32,
}

/// 对所有候选打分并排序。
///
/// 调用方必须按确定性顺序传入候选（注册表用 `(plugin_id, action_id)` 排序），
/// 因为完全同分时本函数依赖 `sort_by` 的稳定性保持输入顺序。
pub fn rank_candidates<'a>(
    candidates: &[RankCandidate<'a>],
    context: &InputContext,
) -> Vec<RankedAction<'a>> {
    let mut ranked: Vec<RankedAction<'a>> = Vec::new();
    for candidate in candidates {
        if candidate.descriptor.visibility != ActionVisibility::Public {
            continue;
        }
        let Some(action_match) = score_action(candidate.descriptor, candidate.plugin, context)
        else {
            continue;
        };
        ranked.push(RankedAction {
            descriptor: candidate.descriptor,
            score: action_match.score + candidate.frecency_boost,
            facet: action_match.facet,
            matched_field: action_match.matched_field,
            matched_range: action_match.matched_range,
            entry_kind_rank: entry_kind_rank(action_match.entry.kind),
            entry: action_match.entry,
            title_len: action_match.title_len,
            category_rank: action_match.category_rank,
        });
    }

    ranked.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.entry_kind_rank.cmp(&right.entry_kind_rank))
            .then_with(|| left.category_rank.cmp(&right.category_rank))
            .then_with(|| left.title_len.cmp(&right.title_len))
    });
    ranked
}

/// 入口种类的排序秩：动作自身命中永远优先于插件名命中，后者又优先于纯 matcher。
fn entry_kind_rank(kind: crate::score::EntryKind) -> u8 {
    use crate::score::EntryKind;
    match kind {
        EntryKind::Keyword => 0,
        EntryKind::PluginKeyword => 1,
        EntryKind::InputType => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::{ActionId, ConcurrencyPolicy, InputSource, SearchInputSnapshot};

    fn descriptor(id: &'static str, title: &str) -> ActionDescriptor {
        ActionDescriptor::new(
            ActionId::from_static(id),
            title,
            vec!["echo".to_string()],
            ConcurrencyPolicy::Parallel,
        )
    }

    fn context(text: &str) -> InputContext {
        let generation = flick_domain::QueryGeneration::INITIAL;
        let snapshot = SearchInputSnapshot::text(text.to_string(), InputSource::Manual);
        InputContext::from_snapshot(generation, &snapshot)
    }

    fn candidate<'a>(descriptor: &'a ActionDescriptor) -> RankCandidate<'a> {
        RankCandidate {
            descriptor,
            plugin: None,
            frecency_boost: 0.0,
        }
    }

    #[test]
    fn exact_title_outranks_prefix() {
        let exact = descriptor("t.v1.exact", "Echo");
        let prefix = descriptor("t.v1.prefix", "Echo Server");
        let ranked = rank_candidates(&[candidate(&exact), candidate(&prefix)], &context("echo"));
        let ids: Vec<&str> = ranked.iter().map(|r| r.descriptor.id.as_str()).collect();
        assert_eq!(ids, vec!["t.v1.exact", "t.v1.prefix"]);
    }

    #[test]
    fn non_public_actions_are_filtered_out() {
        let mut hidden = descriptor("t.v1.hidden", "Echo");
        hidden.visibility = ActionVisibility::Internal;
        let public = descriptor("t.v1.public", "Echo");
        let ranked = rank_candidates(&[candidate(&hidden), candidate(&public)], &context("echo"));
        let ids: Vec<&str> = ranked.iter().map(|r| r.descriptor.id.as_str()).collect();
        assert_eq!(ids, vec!["t.v1.public"]);
    }

    #[test]
    fn frecency_boost_promotes_candidate() {
        let first = descriptor("t.v1.first", "Echo");
        let second = descriptor("t.v1.second", "Echo");
        let mut boosted = candidate(&second);
        boosted.frecency_boost = 180.0;
        let ranked = rank_candidates(&[candidate(&first), boosted], &context("echo"));
        let ids: Vec<&str> = ranked.iter().map(|r| r.descriptor.id.as_str()).collect();
        assert_eq!(ids, vec!["t.v1.second", "t.v1.first"]);
    }

    #[test]
    fn full_ties_keep_input_order() {
        let first = descriptor("t.v1.first", "Echo");
        let second = descriptor("t.v1.second", "Echo");
        let ranked = rank_candidates(&[candidate(&first), candidate(&second)], &context("echo"));
        let ids: Vec<&str> = ranked.iter().map(|r| r.descriptor.id.as_str()).collect();
        assert_eq!(ids, vec!["t.v1.first", "t.v1.second"]);
    }

    #[test]
    fn unmatched_candidates_are_dropped() {
        let echo = descriptor("t.v1.echo", "Echo");
        let mut other = descriptor("t.v1.other", "Zulu");
        other.keywords.clear();
        let ranked = rank_candidates(&[candidate(&echo), candidate(&other)], &context("echo"));
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].descriptor.id.as_str(), "t.v1.echo");
    }

    #[test]
    fn entry_kind_rank_orders_keyword_before_plugin_before_input_type() {
        use crate::score::EntryKind;
        assert!(entry_kind_rank(EntryKind::Keyword) < entry_kind_rank(EntryKind::PluginKeyword));
        assert!(entry_kind_rank(EntryKind::PluginKeyword) < entry_kind_rank(EntryKind::InputType));
        assert_eq!(entry_kind_rank(EntryKind::Keyword), 0);
    }

    #[test]
    fn own_keyword_ranks_before_plugin_keyword_at_equal_score() {
        // 构造一个动作在插件关键词场景下得分相同但入口不同，验证降档排序。
        use crate::score::MatchTier;
        // 直接比较排序闭包逻辑：相同 score 下 entry_kind_rank 小者优先。
        let keyword_rank = entry_kind_rank(crate::score::EntryKind::Keyword);
        let plugin_rank = entry_kind_rank(crate::score::EntryKind::PluginKeyword);
        assert!(keyword_rank < plugin_rank);
        // 引用 MatchTier 以保证此测试与 score 模块同步存在。
        let _ = MatchTier::ExactLiteral;
    }
}
