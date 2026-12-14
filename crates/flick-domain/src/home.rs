//! 主页（Home）视图的数据契约。
//!
//! 设计文档《主页与统一搜索框设计》§7.1：主页需要的全部数据由宿主聚合成
//! 一个 `HomeSnapshot` 一次性下发，外壳只做渲染，不自行访问插件目录或设置库。
//! 本模块只定义纯数据类型，不含 IO。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hotkey::HotkeyBinding;
use flick_plugin::id::ActionId;
use flick_plugin::plugin::PluginRegistrationFailure;
use flick_plugin::settings::{SettingDecl, SettingNamespace, SettingValue};

/// 主页的页签。
///
/// 托盘菜单等宿主侧入口需要直接指定「打开主页并落在某一页」，但主页的渲染
/// 细节属于外壳，宿主不应依赖外壳类型；因此在这里定义一个最小枚举，外壳把
/// 它映射到自己的 `HomePage`。顺序与左侧导航一致。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeTab {
    /// 概览。
    #[default]
    Overview,
    /// 我的插件。
    Plugins,
    /// 快捷方式。
    Shortcuts,
    /// 所有功能。
    Actions,
    /// 偏好设置。
    Preferences,
    /// 关于。
    About,
}

/// 单个插件的磁盘占用，四段分别对应数据/缓存/临时/本体。
///
/// 本体（`body`）指插件二进制或资源目录，当前宿主不统计，恒为 0；
/// 保留字段是为了协议稳定，将来补齐时无需改动外壳。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSize {
    /// 插件数据目录（`DataDirectories::plugin_dir`）字节数。
    pub data: u64,
    /// 插件缓存目录（`DataDirectories::plugin_cache_dir`）字节数。
    pub cache: u64,
    /// 插件临时目录（`DataDirectories::plugin_tmp_dir`）字节数。
    pub tmp: u64,
    /// 插件本体字节数；当前恒为 0。
    pub body: u64,
}

impl PluginSize {
    /// 四段之和。
    pub fn total(&self) -> u64 {
        self.data + self.cache + self.tmp + self.body
    }
}

/// 主页「我的插件」与概览条形图共用的一条插件信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginUsage {
    /// 插件 id（`PluginManifest::id`）。
    pub plugin_id: String,
    /// 展示名。
    pub name: String,
    /// 版本号字符串。
    pub version: String,
    /// 作者。
    pub author: String,
    /// 声明的 Action 数量。
    pub action_count: usize,
    /// 声明的 Surface 数量。
    pub surface_count: usize,
    /// 磁盘占用。
    pub size: PluginSize,
}

/// 主页「所有功能」的一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEntry {
    /// 动作唯一标识。
    pub action_id: ActionId,
    /// 展示标题。
    pub title: String,
    /// 所属插件 id。
    pub plugin_id: String,
}

/// 主页「最近使用」的一行（按插件聚合后的入口）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentEntry {
    /// 被使用次数最多的动作（点击入口时用于回退）。
    pub action_id: ActionId,
    /// 展示标题。
    pub title: String,
    /// 所属插件 id（按此字段去重）。
    pub plugin_id: String,
    /// 所属插件展示名（缺省时回退 plugin_id）。
    pub plugin_name: String,
    /// 所属插件图标（SVG 字符串或相对路径）。
    pub plugin_icon: Option<String>,
    /// 该条目对应的 provider 结果 item id；普通动作（无 item）为 `None`。
    pub item_id: Option<String>,
    /// Provider 结果绑定的不透明输入句柄（`ActionInput` 的 JSON 序列化）；重执行时
    /// 反序列化回 `ActionInput` 重建 `Entry`。普通动作（无 item）为 `None`。
    #[serde(default)]
    pub handle: Option<String>,
    /// 最近一次使用的 Unix 秒。
    pub used_at_secs: u64,
}

/// 主页「偏好设置」的一个命名空间分组。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsPageEntry {
    /// 命名空间。
    pub namespace: SettingNamespace,
    /// 分组标题（`core` 显示「通用」，插件显示插件名）。
    pub label: String,
    /// 该命名空间的全部声明（含 `secret` 项）。
    pub declarations: Vec<SettingDecl>,
    /// 已设置的值；**`secret == true` 的键已从这里剔除**。
    pub values: BTreeMap<String, SettingValue>,
    /// `secret == true` 且已设置值的键名，用于显示「已设置 / 未设置」。
    pub configured: Vec<String>,
    /// 该插件声明的「设置界面」Surface id（若声明了 `settings_surface`）。
    ///
    /// `None` 表示没有专门的设置 Surface；`Some(id)` 时设置页显示「打开设置界面」
    /// 按钮，点击发 [`crate::UiToHost::OpenSurface`]。仅插件命名空间可能有值。
    #[serde(default)]
    pub settings_surface: Option<String>,
}

/// 主页一次性快照。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HomeSnapshot {
    /// 插件列表，按总占用降序。
    pub plugins: Vec<PluginUsage>,
    /// 全局快捷键绑定。
    pub shortcuts: Vec<HotkeyBinding>,
    /// 全部动作，按 `plugin_id` 再按 `title` 排序。
    pub actions: Vec<ActionEntry>,
    /// 设置分组，`core` 在前，插件按 id 升序。
    pub settings: Vec<SettingsPageEntry>,
    /// 最近使用，按时间降序。
    pub recent: Vec<RecentEntry>,
    /// 四个数据根目录，`(名称, 路径)`，名称取 `config`/`data`/`cache`/`runtime`。
    pub paths: Vec<(String, String)>,
    /// 注册失败 / 依赖失败记录，按发生顺序排列。
    pub plugin_failures: Vec<PluginRegistrationFailure>,
    /// 设置页可选主题列表；内置 `gnome` 固定第一。
    pub themes: Vec<flick_plugin::theme::ThemeOption>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 四段体积相加即总量。
    #[test]
    fn plugin_size_total_sums_all_parts() {
        let size = PluginSize {
            data: 10,
            cache: 20,
            tmp: 30,
            body: 40,
        };
        assert_eq!(size.total(), 100);
    }

    /// 全 0 体积的总量仍是 0（条形图据此显示空态）。
    #[test]
    fn empty_plugin_size_has_zero_total() {
        assert_eq!(PluginSize::default().total(), 0);
    }

    /// `RecentEntry` 可携带 provider 结果的 item id。
    #[test]
    fn recent_entry_carries_optional_item() {
        let entry = RecentEntry {
            action_id: ActionId::from_static("flick.builtin.web_search.search"),
            title: "Google".to_string(),
            plugin_id: "flick.builtin.web_search".to_string(),
            plugin_name: "网页收藏".to_string(),
            plugin_icon: None,
            item_id: Some("engine:google".to_string()),
            handle: None,
            used_at_secs: 1_000,
        };
        assert_eq!(entry.item_id.as_deref(), Some("engine:google"));
    }
}
