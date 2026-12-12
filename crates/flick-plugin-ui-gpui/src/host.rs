//! 插件经宿主的出口：一组 `Rc<dyn Fn>` 回调，由宿主（面板 / 独立窗口）实现。
//!
//! 这是 `flick-plugin-ui-gpui` 那套 `NativeSurfaceFactory` 的配套契约：工厂把
//! [`NativeSurfaceHost`] 挂在 [`NativeSurfaceInit`] 上传给插件，插件在 `render`
//! 里调这些回调请求宿主做事。
//!
//! 回调签名都带 `&mut App`，所以**不能**在插件 `render` 期间直接执行——调用
//! 方要先攒起来（见 `view::deferred_host`），等视图不再被借用再落地。

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::App;

use crate::registry::FooterSlotFn;
use flick_plugin_protocol::FooterSlot;

/// 原生 Surface 访问宿主的最小出口。
#[derive(Clone)]
pub struct NativeSurfaceHost {
    /// 请求宿主关闭当前 Surface（走现有 Surface 关闭流程）。
    pub close: Rc<dyn Fn(&mut App)>,
    /// 导航到另一个 Surface：`(cx, plugin_id, surface_id, params)`。
    ///
    /// `plugin_id` 为目标 Surface 所属插件 id（必填），宿主按
    /// `(plugin_id, surface_id)` 精确解析。
    pub navigate: Rc<dyn Fn(&mut App, &str, &str, BTreeMap<String, String>)>,
    /// 返回上一级。
    pub back: Rc<dyn Fn(&mut App)>,
    /// 按自身内容请求窗口位置与尺寸：`(cx, 位置, 尺寸)`，单位逻辑像素。
    ///
    /// 两个参数都是 `Option`，`None` 表示「这一项沿用默认值」：
    /// - 位置 `Some((x, y))`：相对面板窗口左上角的坐标。
    /// - 尺寸 `Some((宽, 高))`：窗口（独立窗形态）或面板卡片（内嵌形态）的大小。
    ///
    /// 内嵌形态两者都生效；独立窗口形态只能改窗口大小——Wayland 下客户端无法
    /// 设定 toplevel 绝对坐标，位置请求会被忽略（合成器决定窗口落在哪块屏）。
    /// 宿主按下限 [`flick_domain::SURFACE_MIN_SIDE`] 与当前屏幕夹取，因此插件
    /// 给出多大的值都不会产生不可用或超出屏幕的窗口。
    ///
    /// 只在**内容几何变化时**调用（例如布局完成后比较新旧值），宿主也会做
    /// 「值没变就早退」的保护；不要在 `render` 里无条件调用，重复请求会引发
    /// 无意义的窗口重排。
    ///  host.resize 的调用时机有两种：插件可以在 create 里立即调（探针就是这么做的），
    /// 也可以在自身 render 里调。这两种时机宿主都处在「借用中」：
    //
    //  - 独立窗：DetachedSurfaceView::new / render 都跑在窗口的 update 栈里。
    // cx.update_window(handle, …) 最终走 App::update_window_erased（gpui-pre-0.3.14/src/app.rs:3361-3382）：
    //    cx.windows.get_mut(window_id).and_then(Option::take) —— 窗口已被取出在栈上，这里拿到 None，
    // 闭包根本不执行，最后 result.context("window not found")（:2460-2474）返回 Err。
    // let _ = 把它吞掉 → 插件请求了尺寸，窗口纹丝不动，且无任何报错。
    //  - 内嵌面板：weak.update(cx, …) 走 EntityMap::update，实体正被租用时会
    // double_lease_panic("update", …)（gpui-pre-0.3.14/src/app/entity_map.rs:192、:311-312，
    // 消息 cannot update {type} while it is already being updated）。那是 panic，不是静默失败。
    pub resize: Rc<dyn Fn(&mut App, Option<(f32, f32)>, Option<(f32, f32)>)>,
    /// 发一条桌面通知：`(cx, 正文)`。
    ///
    /// 宿主转交桌面通知服务（`org.freedesktop.Notifications`），不走面板内
    /// 提示条。通知中心不可用时只记日志，调用方无需处理失败。可在任何时机
    /// 调用（创建期、事件回调、`render` 中由用户交互触发），宿主内部会推迟到
    /// 本轮 effect 再投递，避免在借用窗口/实体时重入。
    pub notice: Rc<dyn Fn(&mut App, &str)>,
    /// 运行期修改宿主搜索框的占位文字：`(cx, 占位文字)`。
    ///
    /// Surface 声明里的 `search_placeholder` 只在注册时确定；插件若要在运行
    /// 期跟随内容变化（例如切换了内部标签页），用这个回调。可在任何时机调用
    /// （创建期、事件回调、`render` 中由用户交互触发），宿主内部会推迟到本轮
    /// effect 再写入输入控件，避免在借用窗口/实体时重入。
    pub set_search_placeholder: Rc<dyn Fn(&mut App, &str)>,
    /// 改写宿主搜索框的文本：`(cx, 新文本)`。
    ///
    /// 用于插件把自身状态回填到搜索框（例如切换了文件类型，仍想保留原关键词）。
    /// 与 `set_search_placeholder` 同理推迟到本轮 effect 再写入，且这次写入
    /// **不会**再回调插件（否则插件与搜索框会互相触发）。`needs_search=false`
    /// 的 Surface 没有搜索框，调用被忽略。
    pub set_search_text: Rc<dyn Fn(&mut App, &str)>,
    /// 写底栏左格（状态 / 结果）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 只有声明了 `NativeSurfaceMeta::footer = true` 的 Surface 才生效，
    /// 否则宿主丢弃这次写入。可在任何时机调用（包括 `render` 内），宿主内部
    /// 推迟到本轮 effect 再写入，避免在借用实体时改状态。
    pub set_status: FooterSlotFn,
    /// 写底栏中格（信息）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 用 [`flick_plugin_protocol::FooterSlot::warning`] /
    /// [`flick_plugin_protocol::FooterSlot::error`] 决定染色，
    /// `info` 为默认色。其余同 [`Self::set_status`]。
    pub set_message: FooterSlotFn,
    /// 写底栏右格（快捷键 / 短帮助）：`(cx, 内容)`，`None` 清空该格。
    ///
    /// 该格渲染时忽略语气，恒用默认色。其余同 [`Self::set_status`]。
    pub set_hint: FooterSlotFn,
    /// 写底栏某一格，格位直接给出来。
    ///
    /// 与上面三个并列存在，是给**跨帧**写回用的：[`Self::set_status`] 等三个
    /// 回调只带值、格位藏在闭包里，进程外那条路（消息队列）需要把格位一起
    /// 带过去。视图内部把前者翻成后者即可。
    pub set_footer_slot: Rc<dyn Fn(&mut App, crate::FooterSlotKind, Option<FooterSlot>)>,
}

impl NativeSurfaceHost {
    /// 全部回调都丢弃的宿主出口：给不关心宿主的测试与占位使用。
    pub fn noop() -> Self {
        Self {
            close: Rc::new(|_| {}),
            navigate: Rc::new(|_, _, _, _| {}),
            back: Rc::new(|_| {}),
            resize: Rc::new(|_, _, _| {}),
            notice: Rc::new(|_, _| {}),
            set_search_placeholder: Rc::new(|_, _| {}),
            set_search_text: Rc::new(|_, _| {}),
            set_status: Rc::new(|_, _| {}),
            set_message: Rc::new(|_, _| {}),
            set_hint: Rc::new(|_, _| {}),
            set_footer_slot: Rc::new(|_, _, _| {}),
        }
    }
}

