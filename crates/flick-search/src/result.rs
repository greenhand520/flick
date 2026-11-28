//! 把内部评分结果投影成对外统一的 `SearchResult`。

use flick_domain::{ActionDescriptor, InvocationTarget, SearchHighlight, SearchResult};

use crate::score::ActionMatch;

/// 把一个 Action 的评分结果投影成统一的 `SearchResult`。
///
/// Phase 2 只填已有字段；`subtitle` / `icon` / `group` 需要
/// `ActionDescriptor` 补齐描述、图标与分类（Phase 4 的 Descriptor 扩展）后才会有值。
pub fn project_action_match(descriptor: &ActionDescriptor, matched: &ActionMatch) -> SearchResult {
    SearchResult {
        id: descriptor.id.as_str().to_string(),
        title: descriptor.title.clone(),
        subtitle: None,
        icon: None,
        score: matched.score,
        target: InvocationTarget::action(descriptor.id.clone()),
        group: None,
        highlight: matched.matched_range.map(|(start, end)| SearchHighlight {
            field: matched.matched_field,
            start,
            end,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::MatchField;

    fn descriptor() -> ActionDescriptor {
        ActionDescriptor::new(
            flick_domain::ActionId::from_static("flick.builtin.echo.v1.echo"),
            "Echo",
            vec!["echo".to_string()],
            flick_domain::ConcurrencyPolicy::Parallel,
        )
    }

    fn matched(range: Option<(usize, usize)>) -> ActionMatch {
        ActionMatch {
            score: 800.0,
            facet: None,
            matched_field: MatchField::Name,
            matched_range: range,
            title_len: 4,
            category_rank: 0,
        }
    }

    #[test]
    fn projection_carries_action_target_and_score() {
        let result = project_action_match(&descriptor(), &matched(None));
        assert_eq!(result.id, "flick.builtin.echo.v1.echo");
        assert_eq!(result.title, "Echo");
        assert_eq!(result.score, 800.0);
        assert_eq!(
            result.target.action_id().map(|id| id.as_str()),
            Some("flick.builtin.echo.v1.echo")
        );
        assert!(result.highlight.is_none());
        assert!(result.subtitle.is_none());
        assert!(result.group.is_none());
    }

    #[test]
    fn projection_maps_range_to_highlight() {
        let result = project_action_match(&descriptor(), &matched(Some((0, 2))));
        assert_eq!(
            result.highlight,
            Some(SearchHighlight {
                field: MatchField::Name,
                start: 0,
                end: 2,
            })
        );
    }

    #[test]
    fn projection_target_is_action_variant() {
        let result = project_action_match(&descriptor(), &matched(None));
        assert!(matches!(result.target, InvocationTarget::Action { .. }));
    }
}
