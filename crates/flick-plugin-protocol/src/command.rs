//! 插件 → 宿主的命令类动作（纯数据，不依赖 gpui）。

use std::collections::BTreeMap;

/// 插件 → 宿主的命令类动作。
///
/// 覆盖「宿主必须立刻动手」的几项：关窗、导航、退栈、改尺寸、提示、打开链接、
/// 系统通知。写底栏、回填结果、数据存储在插件自己手里就地完成，不绕宿主一圈。
///
/// 放在协议层而不是界面层：它是两条通信链路（进程内事件、进程间 IPC）共用的
/// 词汇表，界面库与 `flick-plugin-runner` 都要能看见它，而后者不该链接 gpui。
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceCommand {
    /// 关闭当前 Surface。
    Close,
    /// 导航到另一个 Surface；`plugin_id` 为空表示「当前插件的另一个 Surface」。
    Navigate {
        plugin_id: String,
        surface_id: String,
        params: BTreeMap<String, String>,
    },
    /// 返回上一级（来源 Surface）。
    Back,
    /// 按内容请求窗口尺寸，`None` 表示该项沿用默认。
    Resize {
        min: Option<(f32, f32)>,
        max: Option<(f32, f32)>,
    },
    /// 在宿主面板里显示一条提示。
    Notice(Option<String>),
    /// 用系统默认程序打开链接（`call(HostCall::OpenUrl)`）。
    OpenUrl(String),
    /// 发桌面通知（`call(HostCall::Notify)`）。
    DesktopNotify { title: String, body: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigate_carries_target_and_params() {
        let mut params = BTreeMap::new();
        params.insert("q".to_string(), "天气".to_string());
        let command = SurfaceCommand::Navigate {
            plugin_id: "weather".to_string(),
            surface_id: "forecast".to_string(),
            params: params.clone(),
        };
        // 命令要在 UI 线程之外（IPC 编码前）被比较与克隆，两个派生都不能少。
        assert_eq!(command.clone(), command);
        match command {
            SurfaceCommand::Navigate {
                plugin_id,
                surface_id,
                params: carried,
            } => {
                assert_eq!(plugin_id, "weather");
                assert_eq!(surface_id, "forecast");
                assert_eq!(carried, params);
            }
            other => panic!("变体不对：{other:?}"),
        }
    }

    #[test]
    fn notice_distinguishes_empty_from_present() {
        // 空串是有意义的「清掉提示」，与 `None`（没提要求）必须分得开。
        assert_ne!(
            SurfaceCommand::Notice(None),
            SurfaceCommand::Notice(Some(String::new()))
        );
    }
}
