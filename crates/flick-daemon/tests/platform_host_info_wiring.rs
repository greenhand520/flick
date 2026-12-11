//! daemon 平台门面接线静态检查：宿主信息与通知器都来自同一套平台能力。

const MAIN: &str = include_str!("../src/main.rs");

#[test]
fn daemon_reuses_host_info_for_runtime_and_platform_facade() {
    assert!(
        MAIN.contains("let host_info: Arc<flick_domain::HostInfo> ="),
        "daemon should collect host info once"
    );
    assert!(
        MAIN.contains("ActionRuntime::new(Arc::clone(&host_info), paths)"),
        "runtime should receive the host info snapshot"
    );
    assert!(
        MAIN.contains("PluginPlatformFacade::with_url_opener(")
            && MAIN.contains("Arc::clone(&host_info)")
            && MAIN.contains("Arc::clone(&platform.notifier)"),
        "facade should receive the same host info snapshot and real notifier"
    );
    // 门面的默认构造刻意不拉起浏览器（单测里插件调 open_url 只会空转），
    // 真实的宿主进程必须显式装上系统实现。
    assert!(
        MAIN.contains("flick_platform::SystemUrlOpener"),
        "daemon should hand the facade the real url opener"
    );
}
