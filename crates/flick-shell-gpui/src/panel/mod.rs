//! 搜索面板视图：全屏透明 overlay + 顶部圆角卡片。
//!
//! 窗口本体是全屏透明 overlay（参考 `awari`）：搜索面板只是绘制在其顶部的圆角卡片，
//! 窗口尺寸固定为显示器大小，结果增减只改变卡片高度、不触发 `window.resize`，
//! 从而避免 Wayland 下 resize 引发的键盘/输入法焦点抖动。卡片可在 overlay 内拖动。
//!
//! 生命周期由上层（`lib.rs` 的宿主事件泵）驱动：每次收到 `HostToUi::ShowSearchPanel`
//! 才创建新窗口，收到 `HostToUi::HideSearchPanel` 或用户按 Esc / 点击面板外时
//! `remove_window` 销毁窗口。因此隐藏时没有窗口、不会在任务栏留图标；再次唤起是全新映射的窗口，
//! GNOME 会把新窗口带到前台，从而规避「后台应用无法抢焦点」的问题。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use flick_domain::{FileInput, ImageData, SearchInputSnapshot, SurfaceOpen, UiToHost};
use flick_plugin_ui_gpui::col;

use gpui_kit::component::label::Label;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::*;

use crate::theme::{self, Metrics};

pub(crate) mod events;
pub(crate) mod layout;
pub(crate) mod results;
pub(crate) mod state;
pub(crate) mod surface;
pub mod view;
pub(crate) mod widgets;

pub mod clipboard_watch;
mod input_capture;
mod search_layout;

#[cfg(test)]
pub(crate) mod tests;

pub use events::{
    DEBOUNCE_MILLIS, DetachPayload, Effect, RUNNING_ROW_DELAY_MILLIS, SurfaceFrameInfo, UiEvent,
};
pub use layout::{
    ATTACHMENT_IMAGE_HEIGHT, ATTACHMENT_ROW_HEIGHT, ViewportLimit, desired_size,
    desired_size_with_limit, desired_size_within, recent_section_visible,
    search_footer_visible,
};
pub use state::AppState;
pub(crate) use surface::{plugin_icon_bytes, surface_display};
pub(crate) use view::OpenSurfaceView;
pub use view::PanelView;
use widgets::*;

/// 搜索框附带的非文本内容。
#[derive(Default)]
struct Attachments {
    files: Vec<FileInput>,
    image: Option<ImageData>,
}

impl Attachments {
    /// 用完整快照替换附件；文本快照会清空附件。
    fn replace(&mut self, snapshot: &SearchInputSnapshot) {
        self.files = snapshot.files.clone();
        self.image = snapshot.image.clone();
    }

    /// 是否为空（决定是否需要 chip 行）。
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.image.is_none()
    }
}
