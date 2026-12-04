//! 跨平台外部链接打开工具。
//!
//! 之前直接用 `xdg-open`，只在 Linux 生效。这里按目标平台选择系统命令，
//! 供插件（网页搜索、符号页来源链接等）复用。

/// 根据 URL 返回应执行的程序与参数；不支持的平台返回 `None`。
pub fn open_command(url: &str) -> Option<(&'static str, Vec<String>)> {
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
pub fn open_external(url: &str) -> Result<(), String> {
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
    use super::open_command;

    #[test]
    fn open_command_targets_current_platform() {
        let (program, args) = open_command("https://example.com").expect("supported platform");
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
}
