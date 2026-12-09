//! 把内部评分结果投影成对外统一的 `SearchResult`。

use flick_domain::{
    ActionDescriptor, Entry, ResultGroupKind, RouteItem, SearchHighlight, SearchResult,
};

use crate::score::{ActionMatch, EntryKind};

/// 把一个 Action 的评分结果投影成统一的 `SearchResult`。
///
/// Phase 2 只填已有字段；`subtitle` / `icon` / `group` 需要
/// `ActionDescriptor` 补齐描述、图标与分类（Phase 4 的 Descriptor 扩展）后才会有值。
pub fn project_action_match(descriptor: &ActionDescriptor, matched: &ActionMatch) -> SearchResult {
    SearchResult {
        id: descriptor.id.as_str().to_string(),
        title: matched.entry.label.clone(),
        subtitle: None,
        icon: None,
        score: matched.score,
        entry: Entry::action(descriptor.id.clone()),
        group: None,
        highlight: matched.matched_range.map(|(start, end)| SearchHighlight {
            field: matched.matched_field,
            start,
            end,
        }),
        facet: matched.facet,
        source: None,
        group_kind: match matched.entry.kind {
            EntryKind::Keyword | EntryKind::PluginKeyword => ResultGroupKind::Keyword,
            EntryKind::InputType => ResultGroupKind::InputType,
        },
    }
}

/// 把 runtime 内部的 `RouteItem` 投影成对外的 `SearchResult`。
///
/// `RouteItem` 仍是 runtime 内部的中间形态，协议与 UI 只消费 `SearchResult`。
/// 执行项（父 Action 搜索结果）投影成带实例身份与展示快照的 [`Entry::Invocation`]。
pub fn project_route_item(item: &RouteItem) -> SearchResult {
    let id = if item.item_id.is_empty() {
        format!("action:{}", item.action_id)
    } else {
        item.item_id.clone()
    };
    let entry = match item.execution.as_ref() {
        // 执行项：input 携带父动作激活所需的绑定输入（即历史 handle）。
        Some(exec) => Entry::Invocation(exec.to_entry_invocation()),
        None => Entry::action(item.action_id.clone()),
    };
    SearchResult {
        id,
        title: item.title.clone(),
        subtitle: item.subtitle.clone(),
        icon: None,
        score: item.score,
        entry,
        group: item.parent_action_id.as_ref().map(|parent| parent.to_string()),
        highlight: match (item.matched_field, item.matched_range) {
            (Some(field), Some((start, end))) => Some(SearchHighlight { field, start, end }),
            _ => None,
        },
        facet: item.facet,
        source: None,
        group_kind: item.group_kind,
    }
}

/// 把一批执行结果并入已有结果行。
///
/// 规则：执行项按 `(父 Action, item_id)` 去重后，插到同父 Action 的普通行之后；
/// 找不到父行时追加到末尾。重复项以新分数原位替换。
pub fn merge_execution_results(rows: &mut Vec<SearchResult>, batch: Vec<SearchResult>) {
    for incoming in batch {
        // 提取执行项身份 `(parent_action_id, item_id)`；非执行项直接追加。
        let Some((parent, item_id)) = incoming.entry.as_invocation_key() else {
            rows.push(incoming);
            continue;
        };
        // 执行项继承父 Action 行的分数：子项不应越过父项单独排序。
        let parent_index = rows.iter().position(|row| {
            row.entry.as_invocation_key().is_none()
                && row.entry.action_id() == Some(&parent)
        });
        let mut incoming = incoming;
        if let Some(index) = parent_index {
            incoming.score = rows[index].score;
        }

        let existing = rows.iter().position(|row| {
            row.entry
                .as_invocation_key()
                .is_some_and(|(p, i)| p == parent && i == item_id)
        });
        if let Some(index) = existing {
            rows[index] = incoming;
            continue;
        }
        let insert_at = parent_index.map(|index| index + 1).unwrap_or(rows.len());
        rows.insert(insert_at, incoming);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::{EntryKind, MatchedEntry};
    use flick_domain::{ActionId, ExecutionItem, MatchField};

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
            entry: MatchedEntry {
                label: "Echo".into(),
                facet: None,
                kind: EntryKind::InputType,
            },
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
            result.entry.action_id().map(|id| id.as_str()),
            Some("flick.builtin.echo.v1.echo")
        );
        assert!(result.highlight.is_none());
        assert!(result.subtitle.is_none());
        assert!(result.group.is_none());
    }

    #[test]
    fn project_sets_keyword_group_when_entry_is_keyword() {
        let mut m = matched(None);
        m.entry = MatchedEntry {
            label: "演示".into(),
            facet: None,
            kind: EntryKind::Keyword,
        };
        let r = project_action_match(&descriptor(), &m);
        assert_eq!(r.group_kind, ResultGroupKind::Keyword);
        assert_eq!(r.title, "演示");
    }

    #[test]
    fn project_sets_input_type_group_by_default() {
        let m = matched(None);
        assert_eq!(
            project_action_match(&descriptor(), &m).group_kind,
            ResultGroupKind::InputType
        );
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
    fn projection_entry_is_action_variant() {
        let result = project_action_match(&descriptor(), &matched(None));
        assert!(matches!(result.entry, Entry::Invocation(_)));
        assert!(result.entry.as_invocation_key().is_none());
    }

    /// 构造一个执行项。
    fn execution_item(parent: &str, item_id: &str, title: &str) -> ExecutionItem {
        ExecutionItem {
            item_id: item_id.to_string(),
            parent_action_id: ActionId::new(parent).expect("合法 action id"),
            invocation_id: flick_domain::InvocationId::new(),
            title: title.to_string(),
            subtitle: None,
            icon: None,
            badge: None,
            output: Default::default(),
        }
    }

    #[test]
    fn projection_keeps_route_identity() {
        let item = RouteItem::action(
            ActionId::from_static("flick.builtin.apps.launch"),
            "Firefox",
            1.0,
        );
        let result = project_route_item(&item);
        assert_eq!(result.id, "action:flick.builtin.apps.launch");
        assert_eq!(result.title, "Firefox");
        assert_eq!(
            result.entry.action_id().map(ActionId::as_str),
            Some("flick.builtin.apps.launch")
        );
        assert!(result.entry.as_invocation_key().is_none());
    }

    #[test]
    fn projection_carries_execution_item() {
        let item = RouteItem::execution(
            execution_item("flick.builtin.apps.launch", "app:firefox", "Firefox"),
            0.5,
        );
        let result = project_route_item(&item);
        assert_eq!(result.id, "app:firefox");
        assert_eq!(
            result.entry.as_invocation_key().map(|(_, i)| i),
            Some("app:firefox".to_string())
        );
    }

    #[test]
    fn merge_inserts_execution_after_parent() {
        let parent = RouteItem::action(
            ActionId::from_static("flick.builtin.apps.launch"),
            "Apps",
            1.0,
        );
        let other = RouteItem::action(ActionId::from_static("flick.builtin.echo.v1.echo"), "Echo", 0.9);
        let mut rows = vec![project_route_item(&parent), project_route_item(&other)];
        let exec = project_route_item(&RouteItem::execution(
            execution_item("flick.builtin.apps.launch", "app:firefox", "Firefox"),
            0.5,
        ));
        merge_execution_results(&mut rows, vec![exec]);
        let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, vec!["Apps", "Firefox", "Echo"]);
    }

    #[test]
    fn merge_dedupes_same_execution_item() {
        let mut rows = vec![project_route_item(&RouteItem::action(
            ActionId::from_static("flick.builtin.apps.launch"),
            "Apps",
            1.0,
        ))];
        let first = project_route_item(&RouteItem::execution(
            execution_item("flick.builtin.apps.launch", "app:firefox", "Firefox"),
            0.5,
        ));
        merge_execution_results(&mut rows, vec![first]);
        let second = project_route_item(&RouteItem::execution(
            execution_item("flick.builtin.apps.launch", "app:firefox", "Firefox 2"),
            0.8,
        ));
        merge_execution_results(&mut rows, vec![second]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].title, "Firefox 2");
    }
}
