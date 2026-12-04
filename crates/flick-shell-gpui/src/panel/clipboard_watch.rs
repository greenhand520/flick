//! 应用级剪贴板观察器：只记录内容变化时刻，不解析内容。
//! 轮询任务持有 `&mut AsyncApp`，因此窗口销毁/重建不会丢失观察窗口。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncApp, ClipboardItem};

use crate::panel::input_capture::clipboard_fingerprint;

/// 剪贴板最近一次变化的指纹与时刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClipboardRecent {
    pub fingerprint: u64,
    pub changed_at: Instant,
}

/// 观察器的共享状态：上一帧指纹与变化时刻。
#[derive(Default)]
struct WatchState {
    last_fingerprint: Option<u64>,
    last_change_at: Option<Instant>,
    /// 是否已经建立过剪贴板基线。启动时读取剪贴板失败则首次成功读取只作为基线，
    /// 不视为“刚变化”，避免把应用启动前很久的旧内容误判为最近 5 秒。
    baseline_known: bool,
}

/// 剪贴板观察器句柄；可克隆并跨窗口重建使用。
#[derive(Clone)]
pub(crate) struct ClipboardWatch {
    state: Arc<Mutex<WatchState>>,
}

impl ClipboardWatch {
    /// 轮询周期；只用于发现“内容刚变化”。
    const POLL_INTERVAL: Duration = Duration::from_secs(1);

    /// 启动应用级轮询任务；任务随 `Application` 生命周期结束。
    ///
    /// 启动时先把当前剪贴板作为基线（只记指纹、不记变化时刻），避免应用启动前
    /// 早已存在的旧内容被误判为“最近 5 秒变化”；之后真正的变化才更新时间。
    pub(crate) fn start(cx: &mut App) -> Self {
        let baseline = cx
            .read_from_clipboard()
            .map(|item| clipboard_fingerprint(&item));
        let watch = Self {
            state: Arc::new(Mutex::new(WatchState {
                last_fingerprint: baseline,
                last_change_at: None,
                baseline_known: baseline.is_some(),
            })),
        };
        let state = Arc::clone(&watch.state);
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(Self::POLL_INTERVAL).await;
                let Some(item) = cx.update(|app| app.read_from_clipboard()) else {
                    continue;
                };
                let now = Instant::now();
                let fingerprint = clipboard_fingerprint(&item);
                let mut guard = state.lock().unwrap();
                if !guard.baseline_known {
                    guard.last_fingerprint = Some(fingerprint);
                    guard.baseline_known = true;
                } else if guard.last_fingerprint != Some(fingerprint) {
                    guard.last_fingerprint = Some(fingerprint);
                    guard.last_change_at = Some(now);
                }
            }
        })
        .detach();
        watch
    }

    /// 用当前剪贴板内容刷新观察器；返回该内容的变化记录。
    pub(crate) fn observe(&self, item: &ClipboardItem, now: Instant) -> ClipboardRecent {
        let fingerprint = clipboard_fingerprint(item);
        let mut guard = self.state.lock().unwrap();
        if !guard.baseline_known {
            // 启动时没读到剪贴板（例如 Wayland 窗口尚未获得焦点）：首次成功读取
            // 只建立基线，不能当作“刚刚变化”，否则旧剪贴板会在每次启动时被带入。
            guard.last_fingerprint = Some(fingerprint);
            guard.baseline_known = true;
        } else if guard.last_fingerprint != Some(fingerprint) {
            guard.last_fingerprint = Some(fingerprint);
            guard.last_change_at = Some(now);
        }
        ClipboardRecent {
            fingerprint,
            changed_at: guard.last_change_at.unwrap_or(now),
        }
    }

    /// 若最近一次变化仍在 `window` 内，返回其记录；`window` 为零表示关闭自动粘贴。
    pub(crate) fn recent_at(&self, now: Instant, window: Duration) -> Option<ClipboardRecent> {
        if window.is_zero() {
            return None;
        }
        let guard = self.state.lock().unwrap();
        let changed_at = guard.last_change_at?;
        let recent = now.saturating_duration_since(changed_at) <= window;
        recent.then(|| ClipboardRecent {
            fingerprint: guard.last_fingerprint.unwrap_or_default(),
            changed_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::ClipboardItem;

    #[test]
    fn observe_tracks_change_and_recent_window() {
        let watch = ClipboardWatch {
            state: Arc::new(Mutex::new(WatchState {
                last_fingerprint: None,
                last_change_at: None,
                baseline_known: true,
            })),
        };
        let base = Instant::now();
        let a = ClipboardItem::new_string("a".into());
        let b = ClipboardItem::new_string("b".into());

        let first = watch.observe(&a, base);
        assert_eq!(first.changed_at, base);
        assert_eq!(watch.observe(&a, base + Duration::from_millis(100)), first);
        assert!(
            watch
                .recent_at(base + Duration::from_secs(4), Duration::from_secs(5))
                .is_some()
        );

        let second = watch.observe(&b, base + Duration::from_secs(6));
        assert_eq!(second.changed_at, base + Duration::from_secs(6));
        assert_ne!(first.fingerprint, second.fingerprint);
        assert!(
            watch
                .recent_at(base + Duration::from_secs(12), Duration::from_secs(5))
                .is_none()
        );
    }

    #[test]
    fn missing_startup_baseline_does_not_import_old_clipboard() {
        let base = Instant::now();
        let watch = ClipboardWatch {
            state: Arc::new(Mutex::new(WatchState::default())),
        };
        let old = ClipboardItem::new_string("old".into());

        let first = watch.observe(&old, base);
        assert_eq!(first.changed_at, base);
        // 首次成功读取只建立基线，不算“最近变化”。
        assert!(
            watch
                .recent_at(base + Duration::from_secs(1), Duration::from_secs(5))
                .is_none()
        );
    }

    /// 窗口为零时永远不算「最近」，用于关闭自动粘贴。
    #[test]
    fn zero_autopaste_disables_clipboard_import() {
        let base = Instant::now();
        let watch = ClipboardWatch {
            state: Arc::new(Mutex::new(WatchState {
                last_fingerprint: None,
                last_change_at: None,
                baseline_known: true,
            })),
        };
        let item = ClipboardItem::new_string("zero-window".into());
        watch.observe(&item, base);
        assert!(watch.recent_at(base, Duration::ZERO).is_none());
        assert!(
            watch
                .recent_at(base, Duration::from_secs(5))
                .is_some()
        );
    }
}
