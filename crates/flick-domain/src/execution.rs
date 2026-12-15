//! 搜索阶段通用执行项与调用来源。

use serde::{Deserialize, Serialize};

use flick_plugin::action::ActionInput;
use flick_plugin::id::{ActionId, InvocationId};
use flick_plugin::IconRef;

pub use flick_plugin::ActionSource;

/// 用户对 Execution 项的操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionEventKind {
    /// 用户激活（执行）该条目。
    Activate,
}

/// `search_invocable` Action 返回 `ActionOutcome::Data` 后，
/// Runtime 归一化出的通用执行项。`output` 仅供父 Action 使用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionItem {
    /// 条目在父 Action 内的稳定标识。
    pub item_id: String,
    /// 产出该条目的父 Action。
    pub parent_action_id: ActionId,
    /// 父 Action 本次搜索调用的标识。
    pub invocation_id: InvocationId,
    /// 主标题。
    pub title: String,
    /// 次级说明。
    pub subtitle: Option<String>,
    /// 图标名或标识。
    pub icon: Option<String>,
    /// 角标文本。
    pub badge: Option<String>,
    /// 结构化数据，仅供父 Action 激活时使用。
    pub output: serde_json::Value,
}

impl ExecutionItem {
    /// 把执行项投影成统一的 [`EntryInvocation`]：`output` 反序列化为绑定输入
    /// （历史 handle），标题/图标/角标作为展示快照。
    ///
    /// `output` 无法反序列化为 `ActionInput` 时退化为无输入（不丢条目本身）。
    pub fn to_entry_invocation(&self) -> EntryInvocation {
        let input = serde_json::from_value(self.output.clone())
            .unwrap_or_else(|_| ActionInput::none());
        EntryInvocation {
            action_id: self.parent_action_id.clone(),
            item_id: self.item_id.clone(),
            input,
            display: Some(EntryDisplay {
                title: self.title.clone(),
                subtitle: self.subtitle.clone(),
                icon: self.icon.clone().map(IconRef::Path),
                badge: self.badge.clone(),
                plugin_id: None,
                plugin_name: None,
            }),
        }
    }
}

pub use flick_plugin::search::{Entry, EntryDisplay, EntryInvocation};
