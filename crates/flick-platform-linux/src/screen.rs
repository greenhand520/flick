//! 显示器布局与光标位置探测（**纯 Wayland**，不做任何 X11 分支）。
//!
//! 为什么需要探测：gpui 的 Wayland 后端用 `wl_output` 的**整数**缩放因子换算
//! `Display::bounds()`，在分数缩放（如 2880×1800 @1.6667）下会把逻辑尺寸算小
//! （得到 1440×900，实际应为 1728×1080）。因此不能直接拿 `Display::bounds()` 当
//! 窗口尺寸，改为向合成器（GNOME/Mutter 的 `DisplayConfig`）查询真实逻辑布局。
//!
//! 多显示器策略（全部进程内完成，不 fork 任何外部命令）：
//! - 显示器布局：用 `zbus` 调 Mutter 的 `DisplayConfig.GetCurrentState`，按连接器
//!   取该屏的逻辑原点、缩放比例与当前模式的物理宽高，换算出逻辑宽高；
//! - 光标位置：Wayland 协议本身不提供全局指针查询，改从「合成器侧」读取最新位置：
//!   - GNOME：GNOME Shell 扩展通过 D-Bus `github.flick.Cursor.GetPointer` 暴露；
//!   - Hyprland：IPC socket 的 `cursorpos` 命令。
//!
//! 混合 DPI、负坐标、旋转（90°/270° 交换宽高）都在逻辑显示器这一层统一处理。
//! 任一环节失败都返回 `None`，由调用方回退到「最大化」建窗方案。

pub use flick_platform::screen::MonitorRect;

/// 查询「鼠标所在屏」的逻辑矩形；探测失败返回 `None`。
pub fn pointer_monitor() -> Option<MonitorRect> {
    let (x, y) = cursor_position()?;
    let monitors = monitors();
    if monitors.is_empty() {
        return None;
    }
    // 按逻辑坐标包含判定；指针恰在边界外时退回第一块屏。
    monitors
        .iter()
        .find(|monitor| contains(monitor, x, y))
        .cloned()
        .or_else(|| monitors.into_iter().next())
}

/// 列出全部显示器（逻辑像素）；探测失败返回空列表。
pub fn monitors() -> Vec<MonitorRect> {
    mutter_monitors()
}

/// 主显示器的逻辑矩形。
///
/// Mutter 会显式标记主屏；没有该信息时退回「第一块」。
pub fn primary_monitor() -> Option<MonitorRect> {
    let mutter = mutter_monitors_with_primary();
    if let Some((monitor, _)) = mutter.iter().find(|(_, primary)| *primary) {
        return Some(monitor.clone());
    }
    mutter.into_iter().next().map(|(monitor, _)| monitor)
}

/// 坐标 `(x, y)` 落在哪块显示器上（右/下边界开区间）。
pub fn monitor_at(x: f64, y: f64) -> Option<MonitorRect> {
    monitors()
        .into_iter()
        .find(|monitor| contains(monitor, x, y))
}

/// 按显示器逻辑原点 `(x, y)` 精确匹配显示器。
///
/// 用于插件携带显示器坐标的场景（见 `flick_domain::SurfacePosition`）：
/// 原点比连接器名稳定，插拔后连接器名会变。
pub fn monitor_with_origin(x: f64, y: f64) -> Option<MonitorRect> {
    monitors()
        .into_iter()
        .find(|monitor| (monitor.x - x).abs() < 1.0 && (monitor.y - y).abs() < 1.0)
}

/// 全局光标位置（逻辑像素）。
///
/// 依次尝试 GNOME Shell 扩展的 D-Bus 接口与 Hyprland 的 IPC socket；都没有时
/// 返回 `None`，调用方按「默认屏幕居中」处理。
pub fn cursor_position() -> Option<(f64, f64)> {
    gnome_extension_pointer().or_else(hyprland_pointer)
}

/// GNOME Shell 扩展暴露的光标位置。
///
/// 扩展定期把最新的指针坐标写进自己的状态，宿主只做一次 `GetPointer` 读取，
/// 不注册信号监听。接口约定：
///
/// - 名字 `github.flick.Cursor`
/// - 对象 `/github/flick/Cursor`
/// - 方法 `GetPointer() -> (i32, i32)`
fn gnome_extension_pointer() -> Option<(f64, f64)> {
    let connection = zbus::blocking::Connection::session().ok()?;
    let reply = connection
        .call_method(
            Some("github.flick.Cursor"),
            "/github/flick/Cursor",
            Some("github.flick.Cursor"),
            "GetPointer",
            &(),
        )
        .ok()?;
    let (x, y) = reply.body().deserialize::<(i32, i32)>().ok()?;
    Some((f64::from(x), f64::from(y)))
}

/// Hyprland IPC 的 `cursorpos` 命令；只在其环境变量存在时可用。
fn hyprland_pointer() -> Option<(f64, f64)> {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let path = format!("{runtime}/hypr/{signature}/.socket.sock");
    let mut stream = UnixStream::connect(path).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(120)))
        .ok()?;
    stream.write_all(b"cursorpos").ok()?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).ok()?;
    let (x, y) = reply.trim().split_once(',')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// 与 [`monitors`] 同源，但带上「是否主屏」标记。
fn mutter_monitors_with_primary() -> Vec<(MonitorRect, bool)> {
    let Ok(connection) = zbus::blocking::Connection::session() else {
        return Vec::new();
    };
    let Ok(reply) = connection.call_method(
        Some("org.gnome.Mutter.DisplayConfig"),
        "/org/gnome/Mutter/DisplayConfig",
        Some("org.gnome.Mutter.DisplayConfig"),
        "GetCurrentState",
        &(),
    ) else {
        return Vec::new();
    };
    let body = reply.body();
    let Ok(state) = body.deserialize::<MutterState>() else {
        return Vec::new();
    };
    let logical = &state.2;
    state_to_monitors(&state)
        .into_iter()
        .map(|monitor| {
            let primary = logical
                .iter()
                .any(|entry| entry.4 && monitor_matches_logical(&monitor, entry));
            (monitor, primary)
        })
        .collect()
}

/// 逻辑显示器是否对应探测出来的这块矩形（按原点 + 连接器名）。
fn monitor_matches_logical(monitor: &MonitorRect, logical: &MutterLogicalMonitor) -> bool {
    (monitor.x - f64::from(logical.0)).abs() < 1.0
        && (monitor.y - f64::from(logical.1)).abs() < 1.0
        && logical.5.iter().any(|identity| identity.0 == monitor.name)
}

/// 判断逻辑矩形是否包含给定坐标（右/下边界开区间）。
fn contains(rect: &MonitorRect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

/// 查询 Mutter 的逻辑显示器列表（逻辑像素）；不可用时返回空列表。
///
/// 走 zbus 直接调用 `org.gnome.Mutter.DisplayConfig.GetCurrentState`，不 fork
/// `gdbus`。返回值的签名是
/// `(u32, a((ssss)a(siiddada{sv})a{sv}), a(iiduba(ssss)a{sv}), a{sv})`，
/// 下面按字段顺序定义对应结构体。
fn mutter_monitors() -> Vec<MonitorRect> {
    let Ok(connection) = zbus::blocking::Connection::session() else {
        return Vec::new();
    };
    let Ok(reply) = connection.call_method(
        Some("org.gnome.Mutter.DisplayConfig"),
        "/org/gnome/Mutter/DisplayConfig",
        Some("org.gnome.Mutter.DisplayConfig"),
        "GetCurrentState",
        &(),
    ) else {
        return Vec::new();
    };
    let body = reply.body();
    let Ok(state) = body.deserialize::<MutterState>() else {
        return Vec::new();
    };
    state_to_monitors(&state)
}

/// `GetCurrentState` 的返回结构。
/// 该结构体字段逐一对应 DBus 返回元组，部分字段只用于对齐签名。
#[allow(dead_code)]
#[derive(serde::Deserialize, zbus::zvariant::Type)]
struct MutterState(
    u32,
    Vec<MutterMonitorSpec>,
    Vec<MutterLogicalMonitor>,
    std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
);

/// 单块显示器的规格：身份四元组、支持的模式列表、属性。
/// 该结构体字段逐一对应 DBus 返回元组，部分字段只用于对齐签名。
#[allow(dead_code)]
#[derive(serde::Deserialize, zbus::zvariant::Type)]
struct MutterMonitorSpec(
    (String, String, String, String),
    Vec<MutterMode>,
    std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
);

/// 单个显示模式：id、物理宽高、刷新率、首选缩放、支持的缩放列表、属性。
/// 该结构体字段逐一对应 DBus 返回元组，部分字段只用于对齐签名。
#[allow(dead_code)]
#[derive(serde::Deserialize, zbus::zvariant::Type)]
struct MutterMode(
    String,
    i32,
    i32,
    f64,
    f64,
    Vec<f64>,
    std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
);

/// 逻辑显示器：原点、缩放、旋转、是否主屏、所辖显示器身份、属性。
/// 该结构体字段逐一对应 DBus 返回元组，部分字段只用于对齐签名。
#[allow(dead_code)]
#[derive(serde::Deserialize, zbus::zvariant::Type)]
struct MutterLogicalMonitor(
    i32,
    i32,
    f64,
    u32,
    bool,
    Vec<(String, String, String, String)>,
    std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
);

/// 把结构化结果换算成逻辑矩形（物理宽高 / 缩放，旋转 90°/270° 时交换）。
fn state_to_monitors(state: &MutterState) -> Vec<MonitorRect> {
    let sizes: Vec<(String, f64, f64)> = state
        .1
        .iter()
        .filter_map(|spec| {
            let connector = spec.0.0.clone();
            let mode = spec
                .1
                .iter()
                .find(|mode| is_current(&mode.6))
                .or_else(|| spec.1.first())?;
            Some((connector, f64::from(mode.1), f64::from(mode.2)))
        })
        .collect();

    let mut monitors = Vec::new();
    for logical in &state.2 {
        let Some(connector) = logical.5.first().map(|identity| identity.0.clone()) else {
            continue;
        };
        let Some((_, width, height)) = sizes.iter().find(|(name, _, _)| *name == connector) else {
            continue;
        };
        if logical.2 <= 0.0 {
            continue;
        }
        let (width, height) = logical_size(*width, *height, logical.2, logical.3);
        monitors.push(MonitorRect {
            name: connector,
            x: f64::from(logical.0),
            y: f64::from(logical.1),
            width,
            height,
        });
    }
    monitors
}

/// 属性字典里是否有 `is-current: true`（标记该屏当前使用的模式）。
fn is_current(properties: &std::collections::HashMap<String, zbus::zvariant::OwnedValue>) -> bool {
    properties
        .get("is-current")
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

/// 由物理宽高、缩放比例与旋转（1..=8）算出逻辑宽高。
fn logical_size(width: f64, height: f64, scale: f64, transform: u32) -> (f64, f64) {
    // 缩放换算会带出 `1728.0000411` 这类浮点噪声，取整到逻辑像素。
    let (width, height) = ((width / scale).round(), (height / scale).round());
    // 2/4/6/8 表示旋转 90°/270°（含镜像），此时宽高互换。
    if matches!(transform, 2 | 4 | 6 | 8) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Linux 显示器几何能力。
#[derive(Debug, Default, Clone, Copy)]
pub struct LinuxScreen;

impl flick_platform::ScreenGeometry for LinuxScreen {
    fn monitors(&self) -> Vec<flick_platform::MonitorRect> {
        monitors()
    }
    fn primary_monitor(&self) -> Option<flick_platform::MonitorRect> {
        primary_monitor()
    }
    fn pointer_monitor(&self) -> Option<flick_platform::MonitorRect> {
        pointer_monitor()
    }
    fn monitor_at(&self, x: f64, y: f64) -> Option<flick_platform::MonitorRect> {
        monitor_at(x, y)
    }
    fn monitor_with_origin(&self, x: f64, y: f64) -> Option<flick_platform::MonitorRect> {
        monitor_with_origin(x, y)
    }
    fn cursor_position(&self) -> Option<(f64, f64)> {
        cursor_position()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(name: &str, x: f64, y: f64, width: f64, height: f64) -> MonitorRect {
        MonitorRect {
            name: name.into(),
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn finds_monitor_containing_pointer_with_negative_origin() {
        let monitors = vec![
            rect("left", -1920.0, 0.0, 1920.0, 1080.0),
            rect("main", 0.0, 0.0, 2560.0, 1440.0),
        ];
        let find = |x, y| {
            monitors
                .iter()
                .find(|monitor| contains(monitor, x, y))
                .map(|monitor| monitor.name.as_str())
        };
        assert_eq!(find(-10.0, 100.0), Some("left"));
        assert_eq!(find(2559.0, 1439.0), Some("main"));
        assert_eq!(find(2560.0, 0.0), None);
    }

    #[test]
    fn matches_monitor_by_origin_within_tolerance() {
        let monitors = [rect("a", 1920.0, 0.0, 1920.0, 1080.0)];
        assert!(
            monitors
                .iter()
                .any(|monitor| (monitor.x - 1920.4).abs() < 1.0)
        );
        assert!(
            !monitors
                .iter()
                .any(|monitor| (monitor.x - 1922.0).abs() < 1.0)
        );
    }

    #[test]
    fn logical_size_divides_by_scale_and_swaps_on_rotation() {
        assert_eq!(
            logical_size(2880.0, 1800.0, 1.6666666, 1),
            (1728.0000, 1080.0000)
        );
        let (w, h) = logical_size(2880.0, 1800.0, 2.0, 2);
        assert!((w - 900.0).abs() < 0.001 && (h - 1440.0).abs() < 0.001);
    }
}
