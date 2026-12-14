//! 插件与宿主之间关于**窗口**的那套词汇：一条命令、一个队列、两种执行者。
//!
//! 这是「窗口框架」在界面库里与渲染无关的那一半，**不认识 gpui**：
//!
//! - [`WindowCommand`]：插件想请宿主为该窗口做的一件事，纯数据，可比较、可克隆，
//!   因此也能直接过线（进程外插件把它编成 IPC 帧）。
//! - [`SurfaceQueue`]：插件手里的出口。插件只管往里排命令，不关心谁执行、何时
//!   执行——它可能跑在 `render` 里，此刻宿主正被借用，同步执行必然出问题。
//! - [`CommandQueue`]：队列本体，[`SurfaceQueue`] 的默认实现。
//! - [`SurfaceExecutor`]：谁来执行。宿主侧（gpui）实现它，`&mut App` 只出现在
//!   那个实现里，插件永远看不见。
//!
//! 进程内的 Surface 与进程外的插件进程共用这一份定义：差别只在 `run` 后面接的是
//! 「改本进程的窗口」还是「往 socket 写一帧」。

use std::cell::RefCell;
use std::collections::BTreeMap;

use flick_plugin_protocol::footer::SurfaceFooter;
use flick_plugin_protocol::{FooterSlot, HostCall};

/// 底栏三格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FooterSlotKind {
    /// 左格：状态 / 结果。
    Status,
    /// 中格：信息（报错、警告）。
    Message,
    /// 右格：快捷键 / 短帮助。
    Hint,
}

/// 一次窗口级的请求。
///
/// 不复用 [`HostCall`]：那边是「宿主可能执行的跨插件动作」——有权限含义、要结果；
/// 这里是窗口层面的控制（关掉、跳转、改大小、报提示），一次投递即完成。
#[derive(Debug, Clone, PartialEq)]
pub enum WindowCommand {
    /// 关闭当前 Surface。
    Close,
    /// 导航到某个 Surface。`plugin_id` 为空表示「当前插件的另一个 Surface」。
    Navigate {
        /// 目标 Surface 所属插件；空串表示当前插件。
        plugin_id: String,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 的参数。
        params: BTreeMap<String, String>,
    },
    /// 返回上一级（来源 Surface）。
    Back,
    /// 按内容请求位置与尺寸，`None` 表示该项沿用默认。
    ///
    /// 协议 `SurfaceHost::resize(min, max)` 的两个参数实际语义就是（位置，尺寸），
    /// 这里沿用同一口径。
    Resize {
        /// 相对面板左上角的坐标；独立窗口形态下被忽略（Wayland 下客户端决定不了）。
        position: Option<(f32, f32)>,
        /// 窗口（独立窗）或卡片（内嵌）的尺寸。
        size: Option<(f32, f32)>,
    },
    /// 在宿主面板里显示一条提示；`None` 收起。
    Notice(Option<String>),
    /// 写底栏某一格；`None` 清空该格。
    Footer {
        /// 左 / 中 / 右。
        slot: FooterSlotKind,
        /// 内容。
        value: Option<FooterSlot>,
    },
    /// 请宿主代劳一次有权限含义的调用（打开链接、发通知、跨插件跳转等）。
    Call(HostCall),
}

impl WindowCommand {
    /// 只指定尺寸的 [`Self::Resize`]（不要求位置）。
    pub fn resize(size: Option<(f32, f32)>) -> Self {
        Self::Resize {
            position: None,
            size,
        }
    }
}

/// 插件往队列里排命令的出口。
///
/// 故意只收 `&self`：插件在 `render` 里也拿着它，那边只有不可变借用。
pub trait SurfaceQueue {
    /// 排一条命令，立刻返回。
    fn push(&self, command: WindowCommand);

    /// 写底栏某一格（[`WindowCommand::Footer`] 的简写）。
    fn footer(&self, slot: FooterSlotKind, value: Option<FooterSlot>) {
        self.push(WindowCommand::Footer { slot, value });
    }
}

/// 队列本体：排进去的命令攒着，由调用方在合适的时机取走执行。
///
/// `RefCell` 而不是锁：拼装视图、渲染、取走执行都在同一个 UI 线程上，从不同线程
/// 同时碰它反而是设计错误。
#[derive(Default)]
pub struct CommandQueue {
    pending: RefCell<Vec<WindowCommand>>,
}

impl std::fmt::Debug for CommandQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandQueue")
            .field("queued", &self.pending.borrow().len())
            .finish()
    }
}

impl CommandQueue {
    /// 新建一份空队列。
    pub fn new() -> Self {
        Self::default()
    }

    /// 取走全部待执行命令；取完之后队列为空。
    pub fn take(&self) -> Vec<WindowCommand> {
        std::mem::take(&mut self.pending.borrow_mut())
    }

    /// 队列里还有几条。
    pub fn len(&self) -> usize {
        self.pending.borrow().len()
    }

    /// 队列是否为空。
    pub fn is_empty(&self) -> bool {
        self.pending.borrow().is_empty()
    }
}

impl SurfaceQueue for CommandQueue {
    fn push(&self, command: WindowCommand) {
        self.pending.borrow_mut().push(command);
    }
}

/// 谁来执行队列里的命令。
///
/// 宿主侧实现它（那时才有 `&mut App`）；插件进程实现它（那时是往 socket 写帧）。
/// 实现者拿到的是**已经取出来的**命令，不存在「一边渲染一边改自己」的情况。
pub trait SurfaceExecutor {
    /// 执行一条命令。
    fn run(&mut self, command: WindowCommand);

    /// 依次执行一批命令。
    fn run_all(&mut self, commands: Vec<WindowCommand>) {
        for command in commands {
            self.run(command);
        }
    }
}

/// 一次 flush 里同一格被写多次时只留最后一次。
///
/// 插件常把底栏当状态机用（先写状态、再写提示），逐条执行会让宿主白白重绘
/// 中间态；合并后一次到位。
#[derive(Debug, Default)]
pub struct SlotPicker {
    status: Option<Option<FooterSlot>>,
    message: Option<Option<FooterSlot>>,
    hint: Option<Option<FooterSlot>>,
}

impl SlotPicker {
    /// 记下一次写入。
    pub fn push(&mut self, slot: FooterSlotKind, value: Option<FooterSlot>) {
        match slot {
            FooterSlotKind::Status => self.status = Some(value),
            FooterSlotKind::Message => self.message = Some(value),
            FooterSlotKind::Hint => self.hint = Some(value),
        }
    }

    /// 取出最终结果，按「状态 / 信息 / 提示」顺序。
    pub fn finish(self) -> Vec<(FooterSlotKind, Option<FooterSlot>)> {
        let mut out = Vec::new();
        if let Some(value) = self.status {
            out.push((FooterSlotKind::Status, value));
        }
        if let Some(value) = self.message {
            out.push((FooterSlotKind::Message, value));
        }
        if let Some(value) = self.hint {
            out.push((FooterSlotKind::Hint, value));
        }
        out
    }
}

/// 按格位取底栏里的那一格：写入方只关心「写哪一格」，不关心三格叫什么。
pub fn slot_mut(footer: &mut SurfaceFooter, slot: FooterSlotKind) -> &mut Option<FooterSlot> {
    match slot {
        FooterSlotKind::Status => &mut footer.status,
        FooterSlotKind::Message => &mut footer.message,
        FooterSlotKind::Hint => &mut footer.hint,
    }
}

/// 把一批命令里的底栏写入合并出来，其余命令保持原序返回。
///
/// 底栏写入本来就只落在视图自己身上，单独合并能让「本帧写了几次状态」不产生
/// 几次重绘；`Call` 这类真正要递给宿主的命令不该被合并掉，这里原样保留。
pub fn drain_footer_writes(commands: Vec<WindowCommand>) -> (Vec<WindowCommand>, SlotPicker) {
    let mut picker = SlotPicker::default();
    let mut rest = Vec::new();
    for command in commands {
        match command {
            WindowCommand::Footer { slot, value } => picker.push(slot, value),
            other => rest.push(other),
        }
    }
    (rest, picker)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_with(commands: Vec<WindowCommand>) -> CommandQueue {
        let queue = CommandQueue::new();
        for command in commands {
            queue.push(command);
        }
        queue
    }

    #[test]
    fn commands_are_queued_not_executed() {
        let queue = queue_with(vec![WindowCommand::Close, WindowCommand::Back]);
        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue.take(),
            vec![WindowCommand::Close, WindowCommand::Back]
        );
        assert!(queue.is_empty(), "取走之后队列要清空");
    }

    #[test]
    fn footer_keeps_its_slot() {
        let queue = CommandQueue::new();
        queue.footer(FooterSlotKind::Status, Some(FooterSlot::info("5 个结果")));
        queue.footer(FooterSlotKind::Hint, None);
        assert_eq!(
            queue.take(),
            vec![
                WindowCommand::Footer {
                    slot: FooterSlotKind::Status,
                    value: Some(FooterSlot::info("5 个结果")),
                },
                WindowCommand::Footer {
                    slot: FooterSlotKind::Hint,
                    value: None,
                },
            ]
        );
    }

    #[test]
    fn resize_helper_sets_only_the_size() {
        assert_eq!(
            WindowCommand::resize(Some((640.0, 480.0))),
            WindowCommand::Resize {
                position: None,
                size: Some((640.0, 480.0)),
            }
        );
    }

    /// 底栏写入被合并掉，其余命令按原序留下——插件请求的「打开链接」不能因为
    /// 顺手写了一次底栏就消失。
    #[test]
    fn footer_writes_are_split_out_of_the_stream() {
        let commands = vec![
            WindowCommand::Close,
            WindowCommand::Footer {
                slot: FooterSlotKind::Status,
                value: Some(FooterSlot::info("旧")),
            },
            WindowCommand::Call(HostCall::OpenUrl {
                url: "https://example.com".into(),
            }),
            WindowCommand::Footer {
                slot: FooterSlotKind::Status,
                value: Some(FooterSlot::info("新")),
            },
        ];
        let (rest, picker) = drain_footer_writes(commands);
        assert_eq!(rest.len(), 2);
        assert_eq!(rest[0], WindowCommand::Close);
        assert!(matches!(rest[1], WindowCommand::Call(_)));
        let slots = picker.finish();
        assert_eq!(slots.len(), 1, "同一格只留最后一次");
        assert_eq!(
            slots[0].1.as_ref().map(|slot| slot.text.as_str()),
            Some("新")
        );
    }

    #[test]
    fn slot_picker_orders_status_message_hint() {
        let mut picker = SlotPicker::default();
        picker.push(FooterSlotKind::Hint, Some(FooterSlot::info("esc 关闭")));
        picker.push(FooterSlotKind::Status, Some(FooterSlot::info("2 个结果")));
        picker.push(
            FooterSlotKind::Message,
            Some(FooterSlot::warning("同名文件已存在")),
        );
        let order: Vec<_> = picker.finish().iter().map(|(slot, _)| *slot).collect();
        assert_eq!(
            order,
            vec![
                FooterSlotKind::Status,
                FooterSlotKind::Message,
                FooterSlotKind::Hint
            ]
        );
    }

    /// 执行者按顺序吃下整批命令。
    #[test]
    fn executor_runs_every_command_in_order() {
        #[derive(Default)]
        struct Recorder(Vec<WindowCommand>);
        impl SurfaceExecutor for Recorder {
            fn run(&mut self, command: WindowCommand) {
                self.0.push(command);
            }
        }

        let mut recorder = Recorder::default();
        recorder.run_all(vec![WindowCommand::Close, WindowCommand::Back]);
        assert_eq!(recorder.0, vec![WindowCommand::Close, WindowCommand::Back]);
    }
}
