//! 「文件搜索」动作：`Public` 的「文件搜索」（打开三栏界面）与 `Internal`
//! 的「打开文件」（承载搜索结果行）。
//!
//! 与「网页收藏」同思路：搜索入口交给 Provider，`Internal` 动作只负责
//! 「点结果行之后做什么」，因此同一个动作用 `input.fields` 里的
//! [`PATH_FIELD`] 覆盖全部文件。

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, ActionVisibility,
    ConcurrencyPolicy, InputType, PluginContext,
};
use flick_runtime::ActionHandler;

/// 「文件搜索」动作 id（打开三栏搜索界面）。
pub const OPEN_ACTION_ID: &str = "flick.builtin.file_search.open";
/// 「打开文件」动作 id（结果行重执行）。
pub const OPEN_HIT_ACTION_ID: &str = "flick.builtin.file_search.open_hit";
/// 三栏搜索界面 surface id。
pub const SURFACE_ID: &str = "main";
/// 输入字段名：要打开的绝对路径。
pub const PATH_FIELD: &str = "path";

/// 「文件搜索」描述符：`Public`，用户可像普通动作一样搜索到。
pub fn open_descriptor() -> ActionDescriptor {
    ActionDescriptor::new(
        ActionId::from_static(OPEN_ACTION_ID),
        "文件搜索",
        vec![
            "文件".into(),
            "文件搜索".into(),
            "搜索文件".into(),
            "本地搜索".into(),
            "file".into(),
        ],
        ConcurrencyPolicy::Parallel,
    )
}

/// 「打开文件」描述符：`Internal`，只当结果行的执行入口。
pub fn open_hit_descriptor() -> ActionDescriptor {
    let mut descriptor = ActionDescriptor::new(
        ActionId::from_static(OPEN_HIT_ACTION_ID),
        "打开文件",
        vec!["打开文件".into(), "open file".into()],
        ConcurrencyPolicy::Parallel,
    );
    descriptor.visibility = ActionVisibility::Internal;
    descriptor.input_matchers = vec![flick_domain::InputMatcher::Over {
        label: "打开文件".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    }];
    descriptor
}

/// 「文件搜索」处理器：打开三栏界面。
///
/// 允许携带输入：面板里点动作时把已有文字带进界面（见
/// `open_surface_with_params`），无输入直接打开空界面。
pub struct OpenSearchHandler;

#[async_trait::async_trait]
impl ActionHandler for OpenSearchHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        match request.input.kind {
            InputType::None => Ok(ActionOutcome::open_surface(SURFACE_ID)),
            _ => {
                let query = request.input.text.trim().to_string();
                let mut params = std::collections::BTreeMap::new();
                if !query.is_empty() {
                    params.insert(QUERY_PARAM.to_string(), query);
                }
                Ok(ActionOutcome::open_surface_with_params(SURFACE_ID, params))
            }
        }
    }
}

/// 界面参数：预填的查询文字。
pub const QUERY_PARAM: &str = "query";

/// 「打开文件」处理器：按 [`PATH_FIELD`] 用系统默认程序打开。
pub struct OpenHitHandler;

#[async_trait::async_trait]
impl ActionHandler for OpenHitHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let Some(raw) = request.input.field(PATH_FIELD).map(str::to_string) else {
            return Err(ActionError::InvalidInput {
                message: "没有要打开的文件路径".into(),
            });
        };
        let path = std::path::PathBuf::from(&raw);
        if !path.is_absolute() {
            return Err(ActionError::InvalidInput {
                message: format!("不是绝对路径：{raw}"),
            });
        }
        if !path.exists() {
            return Err(ActionError::Unavailable {
                reason: format!("文件不存在：{raw}"),
            });
        }
        open_path(&path).map_err(|message| ActionError::Unavailable { reason: message })?;
        Ok(ActionOutcome::Notice {
            message: format!("已打开 {}", path.display()),
        })
    }
}

/// 用系统默认程序打开本地路径。
///
/// 领域层只给 `open_url`（只放行 http/https/mailto），本地文件走这里：
/// Linux 用 `xdg-open`，macOS 用 `open`，Windows 用 `cmd /C start`。
pub fn open_path(path: &std::path::Path) -> Result<(), String> {
    let target = path.to_string_lossy().to_string();
    #[cfg(target_os = "linux")]
    let (program, args) = ("xdg-open", vec![target]);
    #[cfg(target_os = "macos")]
    let (program, args) = ("open", vec![target]);
    #[cfg(target_os = "windows")]
    let (program, args) = (
        "cmd",
        vec!["/C".to_string(), "start".to_string(), String::new(), target],
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = target;
        return Err("当前平台不支持打开本地文件".into());
    }
    #[allow(unreachable_code)]
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法打开文件：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flick_domain::ConfigSnapshot;
    use std::sync::Arc;

    use crate::file_search::PLUGIN_ID;

    fn context() -> PluginContext {
        PluginContext::new(
            flick_domain::uncancelable(),
            ConfigSnapshot::empty(),
            PLUGIN_ID,
            Arc::new(flick_domain::NoopPaths),
        )
    }

    fn request(action_id: &'static str, input: flick_domain::ActionInput) -> ActionRequest {
        ActionRequest {
            invocation_id: flick_domain::InvocationId::new(),
            action_id: ActionId::from_static(action_id),
            input,
            source: flick_domain::ActionSource::Ui,
            deadline: flick_domain::Deadline::from_secs(5),
        }
    }

    #[tokio::test]
    async fn open_action_opens_surface() {
        let outcome = OpenSearchHandler
            .invoke(
                request(OPEN_ACTION_ID, flick_domain::ActionInput::none()),
                context(),
            )
            .await
            .expect("打开界面");
        assert_eq!(outcome, ActionOutcome::open_surface(SURFACE_ID));
    }

    #[tokio::test]
    async fn open_action_passes_query_param() {
        let outcome = OpenSearchHandler
            .invoke(
                request(
                    OPEN_ACTION_ID,
                    flick_domain::ActionInput::plain_text("报告"),
                ),
                context(),
            )
            .await
            .expect("打开界面");
        match outcome {
            ActionOutcome::OpenSurface { surface_id, params } => {
                assert_eq!(surface_id, SURFACE_ID);
                assert_eq!(params.get(QUERY_PARAM).map(String::as_str), Some("报告"));
            }
            other => panic!("期望打开界面，实际 {other:?}"),
        }
    }

    #[tokio::test]
    async fn open_hit_requires_path() {
        let error = OpenHitHandler
            .invoke(
                request(
                    OPEN_HIT_ACTION_ID,
                    flick_domain::ActionInput::plain_text("x"),
                ),
                context(),
            )
            .await
            .expect_err("缺路径应报错");
        assert!(matches!(error, ActionError::InvalidInput { .. }));
    }

    #[tokio::test]
    async fn open_hit_rejects_missing_file() {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(
            PATH_FIELD.to_string(),
            "/definitely/not/here.txt".to_string(),
        );
        let error = OpenHitHandler
            .invoke(
                request(
                    OPEN_HIT_ACTION_ID,
                    flick_domain::ActionInput::plain_text("x").with_fields(fields),
                ),
                context(),
            )
            .await
            .expect_err("不存在应报错");
        assert!(matches!(error, ActionError::Unavailable { .. }));
    }

    #[test]
    fn descriptors_have_expected_visibility() {
        assert_eq!(open_descriptor().visibility, ActionVisibility::Public);
        assert_eq!(open_hit_descriptor().visibility, ActionVisibility::Internal);
    }
}
