//! 插件贡献快照与目录访问抽象（Phase 4）。
//!
//! 插件页需要展示「这个插件贡献了哪些 Action / Provider / Surface」，但插件
//! 自身不允许读取宿主已安装的插件清单（硬约束 C3）。因此这里只暴露**单个
//! 插件的贡献快照**：宿主把注册表整理成 [`PluginCatalog`]，再通过
//! [`crate::PluginContext::catalog`] 注入给插件页动作。
//!
//! 注意：该 trait 只提供「按 id 取单个插件」与「列出 id」，不提供跨插件
//! 的检索能力，避免成为绕过 C3 的后门。

use serde::{Deserialize, Serialize};

use crate::descriptor::{ActionMetadata, SearchProviderDescriptor, SurfaceDescriptor};

/// 插件页 Surface 的稳定 id。
pub const PLUGIN_PAGE_SURFACE_ID: &str = "flick.plugin.page";

/// 打开插件页的动作 id（输入为插件 id）。
pub const PLUGIN_PAGE_OPEN_ACTION_ID: &str = "flick.builtin.plugin_page.v1.open";

/// 在插件页内浏览该插件贡献的动作（输入为插件 id）。
pub const PLUGIN_PAGE_BROWSE_ACTION_ID: &str = "flick.builtin.plugin_page.v1.browse";

/// 单个插件的贡献快照。
///
/// 只在打开插件页时构造，字段都是可展示的静态信息，不含任何运行期句柄。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PluginContributions {
    /// 插件 id。
    pub plugin_id: String,
    /// 插件展示名。
    pub name: String,
    /// 插件版本。
    pub version: String,
    /// 插件作者。
    pub author: String,
    /// 插件图标（内嵌 SVG 或相对可执行文件的路径）。
    pub icon: Option<String>,
    /// 该插件声明的动作。
    pub actions: Vec<ActionMetadata>,
    /// 该插件声明的搜索 Provider。
    pub providers: Vec<SearchProviderDescriptor>,
    /// 该插件声明的 Surface。
    pub surfaces: Vec<SurfaceDescriptor>,
}

/// 插件目录：把注册表整理成可查询的只读快照。
///
/// 实现者应是宿主（`flick-runtime` 的注册表快照），插件只读不写。
pub trait PluginCatalog: Send + Sync {
    /// 取某插件的贡献快照；插件不存在时返回 `None`。
    fn contributions(&self, plugin_id: &str) -> Option<PluginContributions>;

    /// 列出所有已注册插件的 id（升序）。
    fn plugin_ids(&self) -> Vec<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空目录的基本行为：取不存在插件返回 `None`，id 列表为空。
    #[test]
    fn empty_catalog_has_no_plugins() {
        struct Empty;
        impl PluginCatalog for Empty {
            fn contributions(&self, _plugin_id: &str) -> Option<PluginContributions> {
                None
            }

            fn plugin_ids(&self) -> Vec<String> {
                Vec::new()
            }
        }

        let catalog = Empty;
        assert!(catalog.contributions("flick.builtin.echo").is_none());
        assert!(catalog.plugin_ids().is_empty());
    }
}
