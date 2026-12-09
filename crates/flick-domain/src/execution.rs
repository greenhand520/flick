//! 搜索阶段通用执行项与调用来源。

use serde::{Deserialize, Serialize};

use crate::action::ActionInput;
use crate::id::{ActionId, InvocationId};
use crate::invocation::InvocationTarget;
use crate::schema::IconRef;

/// 一次 ActionRequest 是由哪个阶段发起的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ActionSource {
    /// 由 UI 搜索面板直接发起。
    #[default]
    Ui,
    /// 由搜索路由阶段发起。
    SearchRoute,
    /// 由 CLI 发起。
    Cli,
    /// 由插件内部发起。
    Plugin,
    /// 由系统事件触发。
    SystemEvent,
    /// 由 MCP 接口发起。
    Mcp,
}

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

/// 一条可执行条目（Entry）——**统一**普通 Action 与 SearchProvider 结果的模型。
///
/// 设计目标：普通 Action（单例，无 item）与 provider 结果（父 Action 下的具体
/// 条目）是同一件事——「一次绑定了输入的 Action 调用」。二者只在两处不同：
///
/// 1. **身份**：普通 Action 用空 `item_id`（等价于只按 action 区分）；provider
///    结果用父 Action 内的稳定 `item_id` 区分同一动作下的多个条目。
/// 2. **展示**：provider 结果的父 Action 往往是 `Internal`（不在 catalog 里），
///    因此展示信息（标题/图标）随条目快照携带；普通 Action 的展示由宿主按
///    ActionId 从 catalog 回查，`display` 留空。
///
/// `input` 即历史设计里的「handle」——一次调用所需的全部绑定输入（含 provider
/// 自定义的结构化字段）。宿主**不解析**它，原样透传给 handler；这样最近使用重执行
/// 与搜索面板点击走**完全相同**的执行路径，无需单独的「激活执行项」协议。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    /// 打开插件 Surface（非 Action 目标，保持独立，因为它不产生使用记录）。
    Surface(InvocationTarget),
    /// 一次 Action 调用：`action_id` + 绑定输入 + 可选实例身份与展示快照。
    Invocation(EntryInvocation),
}

impl Entry {
    /// 构造一条普通 Action 条目（单例，input 为空，展示由 catalog 回查）。
    pub fn action(action_id: ActionId) -> Self {
        Entry::Invocation(EntryInvocation {
            action_id,
            item_id: String::new(),
            input: ActionInput::none(),
            display: None,
        })
    }

    /// 构造一条带绑定输入的普通 Action 条目（如主页「最近使用」的纯文本输入）。
    pub fn action_with_input(action_id: ActionId, input: ActionInput) -> Self {
        Entry::Invocation(EntryInvocation {
            action_id,
            item_id: String::new(),
            input,
            display: None,
        })
    }

    /// 若该条目是 Action 调用，返回其 `action_id`。
    pub fn action_id(&self) -> Option<&ActionId> {
        match self {
            Entry::Invocation(inv) => Some(&inv.action_id),
            Entry::Surface(_) => None,
        }
    }

    /// 转成一次调用的 `InvocationTarget`：`Invocation` → `Action{id,input}`，
    /// `Surface` 原样返回。供协调器把它交给 `InvocationService::invoke`。
    pub fn into_target(self) -> InvocationTarget {
        match self {
            Entry::Surface(target) => target,
            Entry::Invocation(inv) => InvocationTarget::Action {
                action_id: inv.action_id,
                input: inv.input,
            },
        }
    }

    /// 展示用角标：`Invocation` 的 `display.badge`；Surface 无角标。
    pub fn display_badge(&self) -> Option<String> {
        match self {
            Entry::Invocation(inv) => inv.display.as_ref().and_then(|d| d.badge.clone()),
            Entry::Surface(_) => None,
        }
    }

    /// 若该条目是 Surface 目标，返回其 `InvocationTarget`。
    pub fn surface_target(&self) -> Option<&InvocationTarget> {
        match self {
            Entry::Surface(target) => Some(target),
            Entry::Invocation(_) => None,
        }
    }

    /// 若该条目是「带实例身份」的 Action 调用（即搜索结果执行项），
    /// 返回其 `(action_id, item_id)` 去重键；普通 Action 与 Surface 返回 `None`。
    pub fn as_invocation_key(&self) -> Option<(ActionId, String)> {
        match self {
            Entry::Invocation(inv) if inv.has_item() => {
                Some((inv.action_id.clone(), inv.item_id.clone()))
            }
            _ => None,
        }
    }
}

/// 一次 Action 调用的完整描述：稳定身份 + 绑定输入 + 展示快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryInvocation {
    /// 目标 Action。
    pub action_id: ActionId,
    /// 实例稳定标识（在同一 action 下唯一）。
    ///
    /// - 普通单例 Action：空串（使用记录按 `action_id` 聚合）。
    /// - provider 结果：父 Action 内该条目的稳定 id（使用记录按
    ///   `(action_id, item_id)` 分条）。
    pub item_id: String,
    /// 绑定输入（历史「handle」）；宿主不解析，原样透传给 handler。
    #[serde(default = "ActionInput::none")]
    pub input: ActionInput,
    /// 展示快照；普通 Action 为 `None`（由 catalog 回查），provider 结果携带。
    #[serde(default)]
    pub display: Option<EntryDisplay>,
}

impl EntryInvocation {
    /// 该条目是否带实例身份（即是否应作为独立「最近使用」条目而非按 action 聚合）。
    pub fn has_item(&self) -> bool {
        !self.item_id.is_empty()
    }
}

/// provider 结果等「catalog 里查不到」的条目的展示快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryDisplay {
    /// 主标题。
    pub title: String,
    /// 次级说明。
    #[serde(default)]
    pub subtitle: Option<String>,
    /// 图标。
    #[serde(default)]
    pub icon: Option<IconRef>,
    /// 角标文本。
    #[serde(default)]
    pub badge: Option<String>,
    /// 所属插件 id（用于最近使用展示归属）。
    #[serde(default)]
    pub plugin_id: Option<String>,
    /// 所属插件展示名。
    #[serde(default)]
    pub plugin_name: Option<String>,
}
