//! `flick-domain` — Flick 宿主内部的领域类型。
//!
//! 与框架无关、但与**插件无关**的那一半：搜索路由、主页快照、设置 schema、
//! 使用记录、动作执行流水。插件要用的词汇（动作、清单、Surface、主题取值）
//! 在 `flick-plugin`，这里只把它们转出，方便宿主侧继续 `use flick_domain::X`。
//!
//! 本 crate 不依赖 GPUI、Portal、D-Bus、SQLite、Tokio、XDG、systemd 或
//! Unix Socket。

pub mod catalog;
pub mod descriptor;
pub mod execution;
pub mod home;
pub mod hotkey;
pub mod input;
pub mod provider;
pub mod route;
pub mod search;
pub mod ui;
pub mod usage;

pub const APP_NAME: &str = "Flick";
/// 应用在桌面环境中的反向 DNS 标识；同时用作 portal app id、`.desktop`
/// 文件名与 GPUI 窗口的 `app_id`，三者必须一致，否则 GNOME 会显示 "null"。
pub const APP_ID: &str = "io.github.flick";

// 契约层词汇转出：宿主侧几十处 `use flick_domain::X` 不必逐个改成
// `flick_plugin::X`，两边的类型本来就是同一个。
pub use flick_plugin::{
    ActionDescriptor, ActionError, ActionId, ActionInput, ActionOutcome, ActionRequest,
    ActionSource, ActionVisibility, Architecture, Cancellation, CapabilityDependency,
    CapabilityDescriptor, CapabilityError, CapabilityId, CapabilityInvoker, CapabilityRequest,
    CapabilityResponse, CapabilityVersion, Category, ConcurrencyPolicy, Deadline,
    DependencyRequirement, DependencyStatus, ExecutionMode, FileInput, FileMatchType, FileRef,
    IconRef, ImageData, InputField, InputFieldKind, InputMatcher, InputPromptUi, InputSchema,
    InputType, InvocationId, InvocationRequest, InvocationResult, InvocationSource,
    InvocationTarget, InvokeOutcome, KeywordError, KEYWORDS_MAX, KEYWORDS_MIN,
    NativeSurfaceMeta, NoopPaths, normalize_keywords, OperatingSystem, PLUGIN_ICON_PARAM,
    PluginContext, PluginDataError, PluginDataStore, PluginDependency, PluginKind,
    PluginManifest, PluginPaths, PluginPlatform, PluginProfile, PluginRegistrationFailure,
    PluginStartup, QueryGeneration, SettingChange, SettingDecl, SettingKey, SettingKind,
    SettingNamespace, SettingSchema, SettingSecretReader, SettingSnapshot, SettingValue,
    SettingValueError, ConfigSnapshot, ThemeSnapshot, normalize_shortcut,
    SURFACE_MIN_SIDE, SURFACE_TITLE_PARAM, SurfaceDescriptor, SurfaceEvent, SurfaceKind,
    SurfaceOpen, SurfacePlacement, SurfacePosition, SurfaceSessionId, SurfaceSize, ThemeMode,
    uncancelable, Uncancelable, WindowControlStyle,
};

// ─── 插件契约（已搬去 `flick-plugin`）────────────────────────────────
//
// 这些类型现在住在契约层。这里保留**同名子模块**而不是只做扁平 re-export：
// 宿主代码里写的是 `flick_domain::settings::X` / `flick_domain::theme::Y`，
// 模块路径保住，调用方一行都不用改；新代码则应直接 `use flick_plugin::…`。
pub mod cancellation {
    pub use flick_plugin::cancellation::{Cancellation, Uncancelable, uncancelable};
}
pub mod theme {
    pub use flick_plugin::theme::{
        AccentSource, ThemeColor, ThemeOption, ThemePack, ThemePalette, ThemeRadii, ThemeSnapshot,
    };
}
pub mod style {
    pub use flick_plugin::style::{ThemeMode, WindowControlStyle};
}
pub mod settings {
    pub use flick_plugin::settings::{
        ConfigSnapshot, HotkeyError, SettingChange, SettingDecl, SettingKey, SettingKind,
        SettingNamespace, SettingSchema, SettingSecretReader, SettingSnapshot, SettingValue,
        SettingValueError, is_valid_plugin_id, normalize_shortcut,
    };
}
pub mod plugin_data {
    pub use flick_plugin::plugin_data::{PluginDataError, PluginDataStore};
}
pub mod schema {
    pub use flick_plugin::schema::{IconRef, InputField, InputFieldKind, InputSchema};
}

// ─── 宿主内部的领域类型 ──────────────────────────────────────────────
pub use catalog::{PluginCatalog, PluginContributions};
pub use descriptor::{ActionMetadata, SearchProviderDescriptor};
pub use execution::{Entry, EntryDisplay, EntryInvocation, ExecutionEventKind, ExecutionItem};
pub use home::{
    ActionEntry, HomeSnapshot, HomeTab, PluginSize, PluginUsage, RecentEntry, SettingsPageEntry,
};
pub use flick_plugin::HostInfo;
pub use hotkey::{HotkeyBinding, HotkeyBindingId};
pub use input::{
    InputContext, InputFacet, InputFacetKind, InputSource, PathLikeKind, SearchInputSnapshot,
    SearchQuery, UiInputKind,
};
pub use provider::{SearchProvider, SearchProviderPlugin};
pub use route::{MatchField, RouteItem, RouteItemKey, RouteItemKind};
pub use search::{
    ResultGroupKind, ResultSectionKind, SearchHighlight, SearchRequest, SearchResult,
    SearchResultView, SearchScope, SearchSource,
};
pub use ui::{HostToUi, RuntimeStatus, UiIntent, UiToHost};
pub use usage::{UsageDisplay, UsageRecord, UsageStat, UsageStore, now_secs};
