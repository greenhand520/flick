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
pub mod platform;
pub mod plugin;
pub mod plugin_data;
pub mod provider;
pub mod route;
pub mod schema;
pub mod search;
pub mod settings;
pub mod surface;
pub mod theme;
pub mod ui;
pub mod usage;

/// 应用在桌面环境中的反向 DNS 标识；同时用作 portal app id、`.desktop`
/// 文件名与 GPUI 窗口的 `app_id`，三者必须一致，否则 GNOME 会显示 "null"。
pub const APP_ID: &str = "io.github.greenhand520.Flick";

// 为方便使用，在 crate 根目录重新导出关键类型。
pub use action::PluginContext;
pub use cancellation::{Cancellation, Uncancelable, uncancelable};
pub use action::{
    ActionDescriptor, ActionInput, ActionOutcome, ActionRequest, ActionVisibility,
    ConcurrencyPolicy, Deadline, FileInput, FileRef, ImageData, InputType, OutputType,
};
pub use capability::{
    CapabilityDependency, CapabilityDescriptor, CapabilityError, CapabilityId, CapabilityRequest,
    CapabilityResponse, CapabilityVersion,
};
pub use catalog::{
    PLUGIN_PAGE_BROWSE_ACTION_ID, PLUGIN_PAGE_OPEN_ACTION_ID, PLUGIN_PAGE_SURFACE_ID,
    PluginCatalog, PluginContributions,
};
pub use descriptor::{
    ActionMetadata, NativeSurfaceMeta, SearchProviderDescriptor, SurfaceDescriptor,
};
pub use error::ActionError;
pub use execution::{ActionSource, ExecutionEventKind, ExecutionItem};
pub use home::{
    ActionEntry, HomeSnapshot, HomeTab, PluginSize, PluginUsage, RecentEntry, SettingsPageEntry,
};
pub use host::HostInfo;
pub use platform::open_url;
pub use hotkey::{HotkeyBinding, HotkeyBindingId, HotkeyError, normalize_shortcut};
pub use id::{ActionId, InvocationId, QueryGeneration, SurfaceSessionId};
pub use invocation::{
    InputPromptUi, InvocationRequest, InvocationResult, InvokeOutcome, InvocationSource,
    InvocationTarget, SurfaceOpen,
};
pub use input::{
    InputContext, InputFacet, InputFacetKind, InputSource, PathLikeKind, SearchInputSnapshot,
    SearchQuery, UiInputKind,
};
pub use paths::{NoopPaths, PluginPaths};
pub use plugin::*;
pub use provider::SearchProvider;
pub use route::{MatchField, RouteItem, RouteItemKey, RouteItemKind};
pub use schema::{IconRef, InputField, InputFieldKind, InputSchema};
pub use search::{SearchHighlight, SearchRequest, SearchResult, SearchResultView, SearchScope, SearchSource};
pub use settings::{
    ConfigSnapshot, SettingChange, SettingDecl, SettingKey, SettingKind, SettingNamespace,
    SettingSchema, SettingSecretReader, SettingSnapshot, SettingValue, SettingValueError,
};
pub use surface::{
    BadgeTone, ButtonTone, ListItem, SURFACE_SCHEMA_VERSION, SpacerSize, SurfaceContent,
    SurfaceEventKind, SurfaceNode, SurfaceReply,
};
pub use theme::{
    AccentSource, ThemeColor, ThemeOption, ThemePack, ThemePalette, ThemeRadii, ThemeSnapshot,
};
pub use ui::{HostToUi, RuntimeStatus, ThemeMode, UiIntent, UiToHost, WindowControlStyle};
pub use usage::{UsageRecord, UsageStat, UsageStore, now_secs};
