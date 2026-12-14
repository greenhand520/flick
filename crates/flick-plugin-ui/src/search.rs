//! 宿主搜索框投递给 Surface 的事件（纯数据，不依赖 gpui）。

/// 宿主搜索框向原生 Surface 投递的事件。
///
/// 只在 Surface 声明 `needs_search = true` 时产生；插件通过
/// `NativeSurface::with_search` 一次性接上全部三类事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceSearchEvent<'a> {
    /// 文本逐字变化（输入法上屏、粘贴、删除都会走到这里）。
    ///
    /// 焦点从无到有时（Surface 刚打开、搜索框首次获得文本）也会以当前文本
    /// 触发一次，插件无需自己保存初始值。
    Changed { text: &'a str },
    /// 用户清空了搜索框：点了输入框右侧的清除按钮，或把文字删到空。
    Cleared,
    /// 用户提交：在搜索框里按回车，或点了搜索按钮。
    Submitted { text: &'a str },
}
