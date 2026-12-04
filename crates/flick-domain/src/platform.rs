//! 跨平台宿主能力：用系统默认程序打开外部链接。
//!
//! 插件通过 [`crate::action::PluginContext::open_url`] 调用，避免各自硬编码
//! `xdg-open` 等平台命令。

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

/// 用系统默认浏览器打开 URL。
///
/// 只接受以 `http://`、`https://` 或 `mailto:` 开头的链接，其它协议返回错误，
/// 防止插件借助宿主拉起任意本地程序。
pub fn open_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")) {
        return Err(format!("不支持的链接协议: {url}"));
    }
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
}
