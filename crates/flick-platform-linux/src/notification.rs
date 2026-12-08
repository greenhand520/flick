//! 桌面通知：走 D-Bus 的 `org.freedesktop.Notifications`。
//!
//! 动作返回 `ActionOutcome::Notice`、或插件在 Surface 运行期调用
//! `NativeSurfaceHost::notice` 时，宿主都通过这里发系统通知。通知中心不可用
//! （无会话总线、无通知服务）时只记日志，不影响调用方的业务结果。

use std::collections::HashMap;

use zbus::zvariant::Value;

/// 自动消失时间（毫秒）。
const EXPIRE_TIMEOUT_MS: i32 = 5000;

/// 发一条桌面通知，返回是否递交成功。
///
/// 标题固定为 [`flick_domain::APP_NAME`]，正文即动作给的提示；图标沿用
/// [`flick_domain::APP_ID`]——`portal_identity::ensure_icons` 会把同名的 PNG
/// 装进 `hicolor`，通知服务按图标名就能取到。
pub fn notify(body: &str) -> bool {
    match send(flick_domain::APP_NAME, body) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, %body, "failed to post desktop notification");
            false
        }
    }
}

fn send(summary: &str, body: &str) -> zbus::Result<()> {
    let connection = zbus::blocking::Connection::session()?;
    let hints: HashMap<&str, Value<'_>> = HashMap::new();
    // `Notify(app_name, replaces_id, app_icon, summary, body, actions, hints, expire_timeout)`。
    connection.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            flick_domain::APP_NAME,
            0u32,
            flick_domain::APP_ID,
            summary,
            body,
            Vec::<String>::new(),
            hints,
            EXPIRE_TIMEOUT_MS,
        ),
    )?;
    Ok(())
}

pub struct LinuxNotifier;

impl flick_platform::Notifier for LinuxNotifier {
    fn notify(&self, body: &str) -> bool {
        notify(body)
    }
}
