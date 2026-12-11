//! 跨平台宿主能力：用系统默认程序打开外部链接。
//!
//! 领域层只保留契约；这里封装各平台的命令选择。

/// 打开外部链接的实现。
///
/// 宿主经 [`crate::PluginPlatformFacade`] 调用；测试里换成记录型实现，
/// 避免真的拉起浏览器。
pub trait UrlOpener: Send + Sync {
    /// 打开 `url`；协议白名单由 [`open_url_with`] 统一校验，实现里不必重复。
    fn open(&self, url: &str) -> Result<(), String>;
}

/// 根据 URL 返回应执行的程序与参数；不支持的平台返回 `None`。
fn open_command(url: &str) -> Option<(&'static str, Vec<String>)> {
    #[cfg(target_os = "linux")]
    {
        Some(("xdg-open", vec![url.to_string()]))
    }
    #[cfg(target_os = "macos")]
    {
        Some(("open", vec![url.to_string()]))
    }
    #[cfg(target_os = "windows")]
    {
        // Windows 需要 `cmd /C start "" <url>`，空标题参数避免把 URL 当窗口标题。
        Some((
            "cmd",
            vec![
                "/C".to_string(),
                "start".to_string(),
                String::new(),
                url.to_string(),
            ],
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = url;
        None
    }
}

/// 真正拉起系统浏览器的实现：只做协议校验与进程启动。
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemUrlOpener;

impl UrlOpener for SystemUrlOpener {
    fn open(&self, url: &str) -> Result<(), String> {
        let Some((program, args)) = open_command(url) else {
            return Err(format!("当前平台不支持自动打开链接: {url}"));
        };
        std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法打开链接: {error}"))
    }
}

/// 校验链接协议：只放行 `http`、`https`、`mailto`。
///
/// 插件拿到的是 `open_url`，它经宿主门面走到 [`UrlOpener`]；白名单放在这层
/// 而不是各个实现里，保证换成任何实现都不会绕开它。
fn ensure_supported_scheme(url: &str) -> Result<(), String> {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        Ok(())
    } else {
        Err(format!("不支持的链接协议: {url}"))
    }
}

/// 用系统默认浏览器打开 URL。
///
/// 只接受以 `http://`、`https://` 或 `mailto:` 开头的链接，其它协议返回错误，
/// 防止插件借助宿主拉起任意本地程序。
pub fn open_url(url: &str) -> Result<(), String> {
    open_url_with(&SystemUrlOpener, url)
}

/// 用指定实现打开 URL；协议白名单在所有实现之前统一校验。
pub fn open_url_with(opener: &dyn UrlOpener, url: &str) -> Result<(), String> {
    ensure_supported_scheme(url)?;
    opener.open(url)
}

#[cfg(test)]
mod tests {
    use super::{open_command, open_url};

    #[test]
    fn open_command_targets_current_platform() {
        let (program, args) =
            open_command("https://example.com").expect("current platform is supported");
        #[cfg(target_os = "linux")]
        assert_eq!(program, "xdg-open");
        #[cfg(target_os = "macos")]
        assert_eq!(program, "open");
        #[cfg(target_os = "windows")]
        {
            assert_eq!(program, "cmd");
            assert_eq!(args[0], "/C");
        }
        assert!(args.iter().any(|arg| arg == "https://example.com"));
    }

    #[test]
    fn open_url_rejects_unknown_scheme_without_spawning() {
        let error = open_url("file:///etc/passwd").unwrap_err();
        assert!(error.contains("不支持的链接协议"), "{error}");
    }

    /// 换成任何实现都绕不开协议白名单——校验发生在实现之外。
    #[test]
    fn scheme_check_runs_before_the_opener() {
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct RecordingOpener(Arc<Mutex<Vec<String>>>);
        impl super::UrlOpener for RecordingOpener {
            fn open(&self, url: &str) -> Result<(), String> {
                self.0.lock().unwrap().push(url.to_string());
                Ok(())
            }
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let opener = RecordingOpener(Arc::clone(&seen));
        let error = super::open_url_with(&opener, "javascript:alert(1)").unwrap_err();
        assert!(error.contains("不支持的链接协议"), "{error}");
        assert!(seen.lock().unwrap().is_empty(), "不支持的链接不能交给实现");

        super::open_url_with(&opener, "https://example.com").unwrap();
        assert_eq!(*seen.lock().unwrap(), vec!["https://example.com".to_string()]);
    }
}
