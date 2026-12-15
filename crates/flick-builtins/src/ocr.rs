//! OCR 参考插件 —— 演示「能力声明 + 动作 + 系统命令降级」。
//!
//! v1 调用系统 `tesseract`；命令缺失时返回可读提示而不阻塞启动。
//! Surface 编辑器（`ocr.editor`）留待后续版本，当前只暴露动作与能力。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionError, ActionId, ActionOutcome, ActionRequest, CapabilityDescriptor,
    CapabilityId, CapabilityRequest, CapabilityResponse, CapabilityVersion, ConcurrencyPolicy,
    InputSchema, PluginContext, PluginKind, PluginManifest, PluginProfile,
};
use flick_runtime::{ActionHandler, ActionSpec, CapabilityHandler, CapabilitySpec, Plugin};

/// OCR 动作标识。
pub const OCR_ACTION_ID: &str = "flick.builtin.ocr.v1.recognize";
/// OCR 能力标识。
pub const OCR_CAPABILITY_ID: &str = "com.flick.ocr.recognize_image";

/// 识别图片中的文字：写入临时文件后调用 `tesseract`。
fn recognize(image: &flick_domain::ImageData) -> Result<String, String> {
    use std::io::Write;
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "flick-ocr-{}.png",
        flick_domain::InvocationId::new()
    ));
    let mut file = std::fs::File::create(&path).map_err(|e| format!("创建临时文件失败: {e}"))?;
    file.write_all(&image.bytes)
        .map_err(|e| format!("写入临时文件失败: {e}"))?;
    drop(file);

    let output = std::process::Command::new("tesseract")
        .arg(&path)
        .arg("stdout")
        .arg("-l")
        .arg("chi_sim+eng")
        .output();
    let _ = std::fs::remove_file(&path);
    match output {
        Ok(result) if result.status.success() => {
            Ok(String::from_utf8_lossy(&result.stdout).trim().to_string())
        }
        Ok(result) => Err(format!(
            "tesseract 执行失败: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        )),
        Err(error) => Err(format!("未找到 tesseract，无法识别图片: {error}")),
    }
}

/// 动作处理器：要求剪贴板图片输入。
pub struct OcrHandler;

#[async_trait::async_trait]
impl ActionHandler for OcrHandler {
    async fn invoke(
        &self,
        request: ActionRequest,
        _ctx: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let Some(image) = request.input.image.as_ref() else {
            return Err(ActionError::InvalidInput {
                message: "OCR 需要剪贴板图片输入".into(),
            });
        };
        match recognize(image) {
            Ok(text) if text.is_empty() => Ok(ActionOutcome::Notice {
                message: "未识别到文字".into(),
            }),
            Ok(text) => Ok(ActionOutcome::Text(text)),
            Err(message) => Ok(ActionOutcome::Notice { message }),
        }
    }
}

/// 能力处理器：与动作共享同一实现。
pub struct OcrCapability;

#[async_trait::async_trait]
impl CapabilityHandler for OcrCapability {
    async fn invoke(
        &self,
        request: CapabilityRequest,
        _ctx: PluginContext,
    ) -> Result<CapabilityResponse, flick_domain::CapabilityError> {
        let Some(image) = request.input.image.as_ref() else {
            return Err(flick_domain::CapabilityError::InvalidInput {
                message: "需要图片输入".into(),
            });
        };
        recognize(image)
            .map(|text| CapabilityResponse {
                output: ActionOutcome::Text(text),
            })
            .map_err(
                |message| flick_domain::CapabilityError::ProviderUnavailable { plugin_id: message },
            )
    }
}

fn descriptor() -> CapabilityDescriptor {
    CapabilityDescriptor {
        id: CapabilityId::from_static(OCR_CAPABILITY_ID),
        version: CapabilityVersion { major: 1 },
        title: "图片文字识别".into(),
        description: "识别剪贴板图片中的文字，返回纯文本。".into(),
        input_schema: InputSchema::empty(),
        plugin_callable: true,
    }
}

/// OCR 插件。
pub struct OcrPlugin;

impl Plugin for OcrPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "flick.builtin.ocr".into(),
            name: "OCR".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            icon: None,
            keywords: vec!["ocr".into(), "识别".into(), "文字".into()],
            profile: PluginProfile {
                description: "识别图片文字，演示能力（Capability）声明。".into(),
                ..Default::default()
            },
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![descriptor()],
            capability_dependencies: vec![],
            startup: flick_domain::PluginStartup::default(),
            actions: Vec::new(),
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            remote: false,
            descriptor: {
                let mut d = ActionDescriptor::new(
                    ActionId::from_static(OCR_ACTION_ID),
                    "识别图片文字",
                    vec!["ocr".into(), "识别".into(), "文字".into()],
                    ConcurrencyPolicy::Exclusive,
                );
                d.input_matchers = vec![flick_domain::InputMatcher::Img {
                    label: "识别图片文字".into(),
                }];
                d
            },
            handler: Arc::new(OcrHandler),
        }]
    }

    fn capabilities(&self) -> Option<Vec<CapabilitySpec>> {
        Some(vec![CapabilitySpec {
            descriptor: descriptor(),
            handler: Arc::new(OcrCapability),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_declares_plugin_callable_capability() {
        let manifest = OcrPlugin.manifest();
        assert_eq!(manifest.capabilities.len(), 1);
        assert!(manifest.capabilities[0].plugin_callable);
        assert_eq!(manifest.capabilities[0].id.as_str(), OCR_CAPABILITY_ID);
    }

    #[test]
    fn ocr_action_is_exclusive() {
        let actions = OcrPlugin.actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].descriptor.concurrency,
            ConcurrencyPolicy::Exclusive,
            "OCR 是内置动作里最贵的一个，重复触发应被拒绝"
        );
    }
}
