//! `flick-domain` — Flick 运行时的核心领域类型。
//!
//! 本 crate 包含 UI、CLI、Runtime 和 IPC 层共享的
//! 与框架无关的类型。它不依赖 GPUI、Portal、D-Bus、SQLite、Tokio、
//! XDG、systemd 或 Unix Socket；取消能力通过 [`cancellation::Cancellation`]
//! 抽象暴露，具体实现由宿主注入。

pub mod action;
pub mod cancellation;
pub mod capability;
pub mod catalog;
pub mod descriptor;
pub mod error;
pub mod execution;
pub mod home;
pub mod host;
pub mod hotkey;
pub mod id;
pub mod input;
pub mod invocation;
pub mod paths;
pub mod plugin;
pub mod plugin_data;
pub mod plugin_platform;
pub mod provider;
pub mod route;
pub mod schema;
pub mod search;
pub mod settings;
pub mod theme;
pub mod ui;
pub mod usage;

pub const APP_NAME: &str = "Flick";
/// 应用在桌面环境中的反向 DNS 标识；同时用作 portal app id、`.desktop`
/// 文件名与 GPUI 窗口的 `app_id`，三者必须一致，否则 GNOME 会显示 "null"。
pub const APP_ID: &str = "io.github.flick";

// 为方便使用，在 crate 根目录重新导出关键类型。
pub use action::PluginContext;
pub use cancellation::{Cancellation, Uncancelable, uncancelable};
pub use action::{
    ActionDescriptor, ActionInput, ActionOutcome, ActionRequest, ActionVisibility,
    ConcurrencyPolicy, Deadline, FileInput, FileMatchType, FileRef, ImageData, InputMatcher,
    InputType, KeywordError, KEYWORDS_MAX, KEYWORDS_MIN, normalize_keywords,
};
pub use capability::{
    CapabilityDependency, CapabilityDescriptor, CapabilityError, CapabilityId, CapabilityInvoker,
    CapabilityRequest, CapabilityResponse, CapabilityVersion,
};
pub use catalog::{PluginCatalog, PluginContributions};
pub use descriptor::{
    ActionMetadata, NativeSurfaceMeta, SearchProviderDescriptor, SurfaceDescriptor,
};
pub use error::ActionError;
pub use execution::{ActionSource, Entry, EntryDisplay, EntryInvocation, ExecutionEventKind, ExecutionItem};
pub use home::{
    ActionEntry, HomeSnapshot, HomeTab, PluginSize, PluginUsage, RecentEntry, SettingsPageEntry,
};
pub use host::HostInfo;
pub use hotkey::{HotkeyBinding, HotkeyBindingId, HotkeyError, normalize_shortcut};
pub use id::{ActionId, InvocationId, QueryGeneration, SurfaceSessionId};
pub use invocation::{
    InputPromptUi, InvocationRequest, InvocationResult, InvokeOutcome, InvocationSource,
    InvocationTarget, PLUGIN_ICON_PARAM, SURFACE_TITLE_PARAM, SurfaceOpen,
};
pub use input::{
    InputContext, InputFacet, InputFacetKind, InputSource, PathLikeKind, SearchInputSnapshot,
    SearchQuery, UiInputKind,
};
pub use paths::{NoopPaths, PluginPaths};
pub use plugin::*;
pub use plugin_platform::PluginPlatform;
pub use provider::SearchProvider;
pub use route::{MatchField, RouteItem, RouteItemKey, RouteItemKind};
pub use schema::{IconRef, InputField, InputFieldKind, InputSchema};
pub use search::{ResultGroupKind, ResultSectionKind, SearchHighlight, SearchRequest, SearchResult, SearchResultView, SearchScope, SearchSource};
pub use settings::{
    ConfigSnapshot, SettingChange, SettingDecl, SettingKey, SettingKind, SettingNamespace,
    SettingSchema, SettingSecretReader, SettingSnapshot, SettingValue, SettingValueError,
};
pub use theme::{
    AccentSource, ThemeColor, ThemeOption, ThemePack, ThemePalette, ThemeRadii, ThemeSnapshot,
};
pub use ui::{HostToUi, RuntimeStatus, ThemeMode, UiIntent, UiToHost, WindowControlStyle};
pub use usage::{UsageDisplay, UsageRecord, UsageStat, UsageStore, now_secs};
