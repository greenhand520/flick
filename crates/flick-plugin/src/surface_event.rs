//! 视图发给宿主的 Surface 事件。
//!
//! 插件自绘窗口的两个方向里，只有「插件 → 宿主」这一小撮需要跨进程：
//! 关窗、导航、返回、改尺寸、发通知。它们与宿主内部那些 UI 事件（搜索、
//! 主页、设置）混在同一个 `UiToHost` 里，但后者插件根本用不到。
//!
//! 单独成枚举是为了让插件侧只依赖这五个变体：`UiToHost` 把它们作为
//! 一个变体收拢，宿主侧原有的匹配分支多一层转发即可，不必把两个枚举
//! 各自拆成互相引用的两半。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::id::SurfaceSessionId;

/// 插件自绘视图发给宿主的请求。
///
/// 与 `flick_plugin_protocol::SurfaceHost` 的分工：那边是插件代码调用宿主能
/// 力的入口（会先变成窗口命令排队），这边是**已经决定要发出去的**那一帧。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SurfaceEvent {
    /// 用户关闭了某个 Surface 会话。
    Closed {
        /// 被关闭的会话。
        session_id: SurfaceSessionId,
    },
    /// 从当前 Surface 导航到另一个 Surface。
    ///
    /// `plugin_id` 为空表示同插件内跳转；非空时是跨插件跳转，只有宿主能裁决
    /// （进程外用 `HostCall::OpenSurface` 走审批通道）。
    Navigate {
        /// 发起导航的当前 Surface 会话。
        from_session_id: SurfaceSessionId,
        /// 目标 Surface 所属插件 id；空串表示留在本插件内。
        plugin_id: String,
        /// 目标 Surface id。
        surface_id: String,
        /// 目标 Surface 参数。
        params: BTreeMap<String, String>,
    },
    /// 从当前 Surface 返回上一级。
    Back {
        /// 发起返回的当前 Surface 会话。
        from_session_id: SurfaceSessionId,
    },
    /// 当前 Surface 请求改变自身窗口尺寸（逻辑像素，描述**内容区**）。
    ///
    /// 进程内插件直接调 gpui 改窗口，不走这里；只有**进程外插件**的尺寸请求
    /// 需要回到宿主这一侧，由外壳去改它那扇窗。
    Resized {
        /// 发起请求的 Surface 会话。
        session_id: SurfaceSessionId,
        /// 请求的宽高；`None` 表示沿用当前值。
        size: Option<(f32, f32)>,
    },
    /// 插件在 Surface 运行期请求发一条桌面通知。
    ///
    /// 宿主转成 `org.freedesktop.Notifications` 的 `Notify`；外壳自己不画通知条。
    Notice {
        /// 通知正文。
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_event_round_trips() {
        let event = SurfaceEvent::Navigate {
            from_session_id: SurfaceSessionId::new(),
            plugin_id: String::new(),
            surface_id: "page".to_string(),
            params: BTreeMap::from([("k".to_string(), "v".to_string())]),
        };
        let json = serde_json::to_string(&event).expect("序列化");
        let back: SurfaceEvent = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, event);
    }

    #[test]
    fn an_open_ended_resize_carries_no_size() {
        let event = SurfaceEvent::Resized {
            session_id: SurfaceSessionId::new(),
            size: None,
        };
        let json = serde_json::to_string(&event).expect("序列化");
        let back: SurfaceEvent = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back, event);
    }
}
