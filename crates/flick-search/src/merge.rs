//! 搜索结果合并。
//!
//! 只做纯数据操作，不接触 UI 或 Runtime。**不做跨查询累积**：
//! 新一次查询的结果整批替换旧结果；本模块只负责
//! 「把同一次查询的搜索阶段执行项（Execution）插到父 Action 之后」。

use flick_domain::{RouteItem, RouteItemKind};

/// 单次查询结果的硬上限；超出时按分数保留高分项（设计文档 §9 不变量 8）。
pub const MAX_RESULT_ROWS: usize = 200;

/// 超过上限时按分数保留前 [`MAX_RESULT_ROWS`] 项，并恢复原始相对顺序。
fn truncate_by_score(items: &mut Vec<RouteItem>) {
    if items.len() <= MAX_RESULT_ROWS {
        return;
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    // 分数降序；`total_cmp` 让 NaN 也有确定顺序，`sort_by` 是稳定排序。
    order.sort_by(|a, b| items[*b].score.total_cmp(&items[*a].score));
    order.truncate(MAX_RESULT_ROWS);
    // 恢复这些幸存项的原始相对顺序。
    order.sort_unstable();
    *items = order
        .into_iter()
        .map(|index| items[index].clone())
        .collect();
}

/// 把一批搜索阶段执行项并入当前批次结果（设计文档 §7.4）。
///
/// 与普通「整批替换」的区别：
/// 1. 新项**插到父 Action 之后**，而不是追加末尾 —— 执行项必须紧跟父项；
/// 2. 同父的多个执行项**保持批次内的原始顺序**（设计文档 §7.3：按 Runtime 返回顺序排列）；
/// 3. 新项**继承父项分数**，保证父项与子项在按分数重排时不会分离；
/// 4. 找不到父项时追加末尾（父 Action 未命中关键词，只靠 `search_invocable` 产出）。
pub fn merge_execution_batch(accumulated: &mut Vec<RouteItem>, batch: Vec<RouteItem>) {
    for item in batch {
        let key = item.key();
        match accumulated.iter().position(|slot| slot.key() == key) {
            Some(index) => {
                // 同 key：位置不变、分数保持「已继承的父分」。
                //
                // 不能用 `item.score` 与当前分数比较来决定是否替换：执行项的分数
                // 恒被父分覆盖（通常父分 0.1~1.0，而 Runtime 产出的执行项原分是 0.0），
                // 比较结果永远是「不更高」，导致后续批次里更新的内容（标题/副标题/图标）
                // 永远进不来。这里改为「后到者更新内容」：内容取新项，分数钉在父分上。
                let inherited = accumulated[index].score;
                let mut updated = item;
                updated.score = inherited;
                accumulated[index] = updated;
            }
            None => {
                // 父项 id：执行项优先用 `parent_action_id`，缺失时回退 `action_id`。
                let parent = item
                    .parent_action_id
                    .clone()
                    .unwrap_or_else(|| item.action_id.clone());
                let parent_index = accumulated.iter().rposition(|slot| {
                    slot.kind == RouteItemKind::Action && slot.action_id == parent
                });
                // 继承父项分数；父项缺席时保留原分数（通常为 0.0）。
                let mut item = item;
                if let Some(index) = parent_index {
                    item.score = accumulated[index].score;
                }
                // 插到「父项及其已有的同父子项」之后，避免多个子项互相挤到对方前面。
                let mut insert_at = parent_index
                    .map(|index| index + 1)
                    .unwrap_or(accumulated.len());
                while insert_at < accumulated.len()
                    && accumulated[insert_at].kind == RouteItemKind::Execution
                    && accumulated[insert_at].parent_action_id.as_ref() == Some(&parent)
                {
                    insert_at += 1;
                }
                accumulated.insert(insert_at, item);
            }
        }
    }
    truncate_by_score(accumulated);
}

    #[cfg(test)]

mod tests {
    use super::*;
    use flick_domain::{ActionId, ExecutionItem, InvocationId};

    /// 构造一个普通 Action 候选。
    fn action(id: &'static str, title: &str, score: f64) -> RouteItem {
        RouteItem::action(ActionId::from_static(id), title, score)
    }

/// 构造一个父 Action 下的执行项。
    fn execution(parent: &'static str, title: &str, score: f64) -> RouteItem {
        let item = ExecutionItem {
            item_id: format!("{parent}:{title}"),
            parent_action_id: ActionId::from_static(parent),
            invocation_id: InvocationId::new(),
            title: title.into(),
            subtitle: None,
            icon: None,
            badge: None,
            output: Default::default(),
        };
        RouteItem::execution(item, score)
    }

    /// 同一执行项在后续批次带来更新内容：内容更新，分数仍钉在父分上。
    #[test]
    fn merge_execution_batch_updates_content_of_existing_item() {
        // 用固定 `item_id` 构造执行项，让两批次的 key 相同、内容不同。
        fn exec(parent: &'static str, subtitle: &str) -> RouteItem {
            let item = ExecutionItem {
                item_id: "shared-item".into(),
                parent_action_id: ActionId::from_static(parent),
                invocation_id: InvocationId::new(),
                title: "child".into(),
                subtitle: Some(subtitle.into()),
                icon: None,
                badge: None,
                output: Default::default(),
            };
            RouteItem::execution(item, 0.0)
        }

        let mut accumulated = vec![action("a.v1.one", "A", 0.8)];
        merge_execution_batch(&mut accumulated, vec![exec("a.v1.one", "旧副标题")]);
        assert_eq!(accumulated.len(), 2);

        // 第二批新内容分数仍是 0.0，低于继承的 0.8：内容必须更新，但不能重复。
        merge_execution_batch(&mut accumulated, vec![exec("a.v1.one", "新副标题")]);
        assert_eq!(
            accumulated.len(),
            2,
            "same execution item must not duplicate"
        );
        assert_eq!(accumulated[1].score, 0.8, "score stays pinned to parent");
        assert_eq!(
            accumulated[1].subtitle.as_deref(),
            Some("新副标题"),
            "execution item content must follow the latest batch"
        );
    }

    /// 执行项插到父 Action 之后；父项在末尾时追加末尾。
    #[test]
    fn merge_execution_batch_inserts_after_parent() {
        let mut accumulated = vec![
            action("a.v1.one", "A", 1.0),
            action("b.v1.two", "B", 0.9),
            action("c.v1.three", "C", 0.8),
        ];
        merge_execution_batch(
            &mut accumulated,
            vec![execution("b.v1.two", "B child", 0.0)],
        );
        let titles: Vec<&str> = accumulated.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "B", "B child", "C"]);

        // 父项在末尾时子项追加末尾。
        let mut tail = vec![action("a.v1.one", "A", 1.0)];
        merge_execution_batch(&mut tail, vec![execution("a.v1.one", "A child", 0.0)]);
        let titles: Vec<&str> = tail.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "A child"]);
    }

    /// 执行项继承父项分数，且同 key 重复到达时不重复插入。
    #[test]
    fn merge_execution_batch_inherits_parent_score_and_dedups() {
        let mut accumulated = vec![action("a.v1.one", "A", 0.8)];
        merge_execution_batch(&mut accumulated, vec![execution("a.v1.one", "child", 0.0)]);
        assert_eq!(accumulated.len(), 2);
        assert_eq!(accumulated[1].score, 0.8, "child must inherit parent score");

        // 同一子项再到达一次（批次自带更高分）：原位替换内容，但分数仍跟随父项，
        // 否则 `truncate_by_score` 可能保留子项却砍掉父项，产生孤儿执行项。
        merge_execution_batch(&mut accumulated, vec![execution("a.v1.one", "child", 0.9)]);
        assert_eq!(accumulated.len(), 2);
        assert_eq!(
            accumulated[1].score, 0.8,
            "child score stays pinned to parent"
        );
    }

    /// 同一父 Action 下的多个执行项保持批次内的原始顺序（设计文档 §7.3）。
    #[test]
    fn merge_execution_batch_keeps_sibling_order() {
        let mut accumulated = vec![action("a.v1.one", "A", 1.0), action("b.v1.two", "B", 0.9)];
        merge_execution_batch(
            &mut accumulated,
            vec![
                execution("a.v1.one", "c1", 0.0),
                execution("a.v1.one", "c2", 0.0),
                execution("a.v1.one", "c3", 0.0),
            ],
        );
        let titles: Vec<&str> = accumulated.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "c1", "c2", "c3", "B"]);
    }

    /// 超过上限时按分数保留高分行，并恢复原始相对顺序。
    #[test]
    fn over_limit_keeps_highest_scores_in_original_order() {
        let mut items: Vec<RouteItem> = (0..MAX_RESULT_ROWS + 5)
            .map(|i| action("a.v1.x", &format!("T{i}"), i as f64))
            .collect();
        // 把最后几项给最高分，确保是「按分数」而不是「按位置」保留。
        for item in items.iter_mut().skip(MAX_RESULT_ROWS) {
            item.score = 9999.0;
        }
        truncate_by_score(&mut items);
        assert_eq!(items.len(), MAX_RESULT_ROWS);
        assert_eq!(items.last().unwrap().score, 9999.0);
    }
}
