//! 验证宿主注入的平台能力能到达插件调用上下文。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use flick_domain::*;
use flick_runtime::{ActionHandler, ActionRuntime, ActionSpec, Plugin};

#[derive(Default)]
struct RecordingPlatform {
    events: Arc<Mutex<Vec<String>>>,
}

impl PluginPlatform for RecordingPlatform {
    fn notify(&self, body: &str) -> bool {
        self.events.lock().unwrap().push(format!("notify:{body}"));
        true
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.events.lock().unwrap().push(format!("open:{url}"));
        Ok(())
    }
}

struct Recorder {
    seen: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ActionHandler for Recorder {
    async fn invoke(
        &self,
        _r: ActionRequest,
        c: PluginContext,
    ) -> Result<ActionOutcome, ActionError> {
        let platform = c.platform().expect("platform should be injected");
        platform.notify("from plugin");
        platform
            .open_url("https://example.com")
            .map_err(|reason| ActionError::Unavailable { reason })?;
        self.seen.lock().unwrap().push("invoked".to_string());
        Ok(ActionOutcome::Text("ok".into()))
    }
}

struct DemoPlugin {
    seen: Arc<Mutex<Vec<String>>>,
}

impl Plugin for DemoPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "demo.platform".into(),
            name: "Platform Demo".into(),
            author: "Flick".into(),
            version: "1.0.0".into(),
            kind: PluginKind::BuiltInRust,
            keywords: vec![],
            icon: None,
            profile: PluginProfile::default(),
            permissions: vec![],
            plugin_dependencies: vec![],
            settings: vec![],
            supported_os: vec![],
            supported_architectures: vec![],
            capabilities: vec![],
            capability_dependencies: vec![],
        }
    }

    fn actions(&self) -> Vec<ActionSpec> {
        vec![ActionSpec {
            descriptor: ActionDescriptor::new(
                ActionId::new("demo.platform.act").unwrap(),
                "Act".to_string(),
                vec!["kw".into()],
                ConcurrencyPolicy::Parallel,
            ),
            handler: Arc::new(Recorder {
                seen: Arc::clone(&self.seen),
            }),
        }]
    }
}

fn request() -> ActionRequest {
    let mut req = ActionRequest::new_echo("x");
    req.action_id = ActionId::from_static("demo.platform.act");
    req
}

fn completed(outcome: InvokeOutcome) -> ActionOutcome {
    match outcome {
        InvokeOutcome::Completed(outcome) => outcome,
        other => panic!("expected Completed, got {other:?}"),
    }
}

#[tokio::test]
async fn injected_platform_reaches_plugin_context() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let rt = ActionRuntime::new(Arc::new(HostInfo::default()), Arc::new(NoopPaths));
    rt.set_platform(Arc::new(RecordingPlatform {
        events: Arc::clone(&events),
    }));
    rt.register_plugin(&DemoPlugin {
        seen: Arc::clone(&seen),
    })
    .await
    .unwrap();

    let outcome = completed(rt.invoke(request()).await);
    assert!(matches!(outcome, ActionOutcome::Text(_)));
    assert_eq!(*seen.lock().unwrap(), vec!["invoked".to_string()]);
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            "notify:from plugin".to_string(),
            "open:https://example.com".to_string(),
        ]
    );
}
