//! `flick-plugin` — 插件契约层。
//!
//! 本 crate 是**进程内插件与进程外插件共用的唯一词汇层**：插件作者实现的
//! trait、插件声明的元数据、动作与 Surface 的领域类型、宿主动态推给插件的
//! 主题取值，都在这里。它不依赖 tokio，也不持有任何注册表状态。
//!
//! 为什么这些类型不留在 `flick-domain`：id 层面两边都要用，但 domain 里
//! 混着大量宿主内部概念（搜索路由、主页快照、设置 schema、使用记录）。
//! 插件作者只该看见自己用得上的那一半，所以插件相关的整块搬到了这里，
//! domain 反过来依赖本 crate。

pub mod action;
pub mod cancellation;
pub mod capability;
mod contract;
mod dependency;
pub mod descriptor;
pub mod error;
pub mod host;
pub mod id;
pub mod invocation;
mod manifest;
pub mod paths;
pub mod plugin;
pub mod plugin_data;
pub mod plugin_platform;
pub mod schema;
pub mod settings;
pub mod style;
pub mod theme;
pub mod surface_event;

pub use action::{
    ActionDescriptor, ActionInput, ActionOutcome, ActionRequest,
    ActionSource, ActionVisibility, ConcurrencyPolicy, Deadline, FileInput, FileMatchType,
    FileRef, ImageData, InputMatcher, InputType, KeywordError, PluginContext, KEYWORDS_MAX,
    KEYWORDS_MIN, normalize_keywords,
};
pub use cancellation::{Cancellation, Uncancelable, uncancelable};
pub use capability::{
    CapabilityDependency, CapabilityDescriptor, CapabilityError, CapabilityId, CapabilityInvoker,
    CapabilityRequest, CapabilityResponse, CapabilityVersion,
};
pub use contract::{
    ActionHandler, ActionSpec, CapabilityHandler, CapabilitySpec, Plugin, PluginLifecycle,
    PluginRegistrationError, PluginRuntimeError, PluginUiFactory, SearchProviders,
    SettingsProvider, SurfaceSession,
};
pub use dependency::{DependencyResolution, resolve_dependencies};
pub use descriptor::{NativeSurfaceMeta, SurfaceDescriptor};
pub use error::ActionError;
pub use id::{ActionId, InvocationId, QueryGeneration, SurfaceSessionId};
pub use invocation::{
    InputPromptUi, InvocationRequest, InvocationResult, InvocationSource, InvocationTarget,
    InvokeOutcome, PLUGIN_ICON_PARAM, SURFACE_TITLE_PARAM, SurfaceOpen,
};
pub use manifest::validate_manifest;
pub use paths::{NoopPaths, PluginPaths};
pub use plugin::{
    Architecture, Category, DependencyRequirement, DependencyStatus, ExecutionMode, OperatingSystem,
    PluginDependency, PluginKind, PluginManifest, PluginProfile, PluginRegistrationFailure,
    PluginStartup, SurfaceKind, SurfacePlacement, SurfacePosition, SurfaceSize, SURFACE_MIN_SIDE,
};
pub use host::HostInfo;
pub use plugin_data::{PluginDataError, PluginDataStore};
pub use plugin_platform::PluginPlatform;
pub use schema::{IconRef, InputField, InputFieldKind, InputSchema};
pub use settings::{
    ConfigSnapshot, HotkeyError, SettingChange, SettingDecl, SettingKey, SettingKind,
    SettingNamespace, SettingSchema, SettingSecretReader, SettingSnapshot, SettingValue,
    SettingValueError, is_valid_plugin_id, normalize_shortcut,
};
pub use style::{ThemeMode, WindowControlStyle};
pub use theme::{
    AccentSource, ThemeColor, ThemeOption, ThemePack, ThemePalette, ThemeRadii, ThemeSnapshot,
};
pub use surface_event::SurfaceEvent;
