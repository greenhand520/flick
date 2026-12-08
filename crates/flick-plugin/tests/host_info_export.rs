//! `flick-plugin` 必须转出 HostInfo，插件无需直接依赖 flick-domain。

#[test]
fn host_info_is_reexported() {
    let _: flick_plugin::HostInfo = flick_plugin::HostInfo::default();
}
