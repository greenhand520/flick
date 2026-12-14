//! 集成测试：插件注册失败只记录，不阻断后续注册。

use std::sync::Arc;

use flick_domain::{
    ActionDescriptor, ActionId, ConcurrencyPolicy, DependencyRequirement, PluginDependency,
    PluginKind, PluginManifest, PluginProfile,
};
use flick_runtime::{ActionRuntime, Plugin};

struct NoopHandler;

#[async_trait::async_trait]
impl flick_runtime::ActionHandler for NoopHandler {
    async fn invoke(
        &self,
        _request: flick_domain::ActionRequest,
        _context: flick_domain::PluginContext,
    ) -> Result<flick_domain::ActionOutcome, flick_domain::ActionError> {
        Ok(flick_domain::ActionOutcome::Data(serde_json::json!({})))
    }
}

struct P {
    m: PluginManifest,
    a: Vec<flick_runtime::ActionSpec>,
}

impl Plugin for P {
    fn manifest(&self) -> PluginManifest {
        self.m.clone()
    }

    fn actions(&self) -> Vec<flick_runtime::ActionSpec> {
        // `ActionSpec` 没有 Clone：逐项复制 descriptor，handler 用 Arc 共享。
        self.a
            .iter()
            .map(|spec| flick_runtime::ActionSpec {
                remote: false,
                descriptor: spec.descriptor.clone(),
                handler: Arc::clone(&spec.handler),
            })
            .collect()
    }
}

fn manifest(id: &str) -> PluginManifest {
    PluginManifest {
        id: id.into(),
        name: "Demo".into(),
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
        startup: flick_domain::PluginStartup::default(),
        actions: Vec::new(),
    }
}

fn spec(action_id: &str) -> flick_runtime::ActionSpec {
    flick_runtime::ActionSpec {
        remote: false,
        descriptor: ActionDescriptor::new(
            ActionId::new(action_id).unwrap(),
            "T",
            vec!["x".into()],
            ConcurrencyPolicy::Parallel,
        ),
        handler: Arc::new(NoopHandler),
    }
}

#[tokio::test]
async fn action_id_equal_to_plugin_id_is_recorded_and_skipped() {
    let runtime = ActionRuntime::default();
    let plugin = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin")],
    };
    assert!(runtime.register_plugin(&plugin).await.is_err());
    assert!(
        !runtime
            .registered_plugin_ids()
            .await
            .contains(&"demo.plugin".to_string())
    );
    let failures = runtime.registration_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].plugin_id, "demo.plugin");
    assert!(failures[0].summary.contains("动作 id 不能与插件 id 相同"));
}

#[tokio::test]
async fn duplicate_plugin_id_is_recorded() {
    let runtime = ActionRuntime::default();
    runtime
        .register_plugin(&P {
            m: manifest("demo.plugin"),
            a: vec![spec("demo.plugin.run")],
        })
        .await
        .unwrap();
    let second = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.other")],
    };
    assert!(runtime.register_plugin(&second).await.is_err());
    assert!(
        runtime.registration_failures()[0]
            .summary
            .contains("插件 id 已被占用")
    );
    assert!(
        runtime
            .registered_plugin_ids()
            .await
            .contains(&"demo.plugin".to_string())
    );
}

#[tokio::test]
async fn missing_required_dependency_is_recorded() {
    let runtime = ActionRuntime::default();
    let mut m = manifest("demo.dependent");
    m.plugin_dependencies.push(PluginDependency {
        plugin_id: "missing.plugin".into(),
        requirement: DependencyRequirement::Required,
    });
    runtime
        .register_plugin(&P {
            m,
            a: vec![spec("demo.dependent.run")],
        })
        .await
        .unwrap();
    runtime.resolve_dependencies().await;
    let failures = runtime.registration_failures();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].summary.contains("缺少必需依赖"));
    assert_eq!(
        runtime.unavailable_plugin_ids().await,
        vec!["demo.dependent".to_string()]
    );
}

#[tokio::test]
async fn resolve_dependencies_does_not_duplicate_failures() {
    let runtime = ActionRuntime::default();
    let mut m = manifest("demo.dependent");
    m.plugin_dependencies.push(PluginDependency {
        plugin_id: "missing.plugin".into(),
        requirement: DependencyRequirement::Required,
    });
    runtime
        .register_plugin(&P {
            m,
            a: vec![spec("demo.dependent.run")],
        })
        .await
        .unwrap();
    runtime.resolve_dependencies().await;
    runtime.resolve_dependencies().await;
    assert_eq!(runtime.registration_failures().len(), 1);
}

#[tokio::test]
async fn successful_re_registration_clears_failure() {
    let runtime = ActionRuntime::default();
    let bad = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin")],
    };
    assert!(runtime.register_plugin(&bad).await.is_err());
    assert_eq!(runtime.registration_failures().len(), 1);

    let good = P {
        m: manifest("demo.plugin"),
        a: vec![spec("demo.plugin.run")],
    };
    runtime.register_plugin(&good).await.unwrap();
    assert!(runtime.registration_failures().is_empty());
}

/// 注册失败除了留记录，还要写一行错误日志。
///
/// 光记不日志的后果是：宿主在控制台跑的时候，插件装了没生效却一点声音都没有，
/// 只有打开主页才看得到一条说明。这里用 `tracing` 的捕获层把日志抓下来验证。
#[test]
fn a_failed_registration_is_logged_at_error_level() {
    use std::sync::{Arc as StdArc, Mutex as StdMutex};

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    #[derive(Default)]
    struct Captured {
        messages: StdMutex<Vec<String>>,
        levels: StdMutex<Vec<tracing::Level>>,
    }

    struct FieldGrab<'a>(&'a mut String);

    impl Visit for FieldGrab<'_> {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.push_str(&format!("{}={value} ", field.name()));
        }
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }

    impl Subscriber for Captured {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _span: &Id, _values: &Record<'_>) {}
        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut buffer = String::new();
            event.record(&mut FieldGrab(&mut buffer));
            self.messages.lock().unwrap().push(buffer);
            self.levels.lock().unwrap().push(*event.metadata().level());
        }
        fn enter(&self, _span: &Id) {}
        fn exit(&self, _span: &Id) {}
    }

    let captured = StdArc::new(Captured::default());
    let subscriber = captured.clone();
    let _guard = tracing::subscriber::with_default(subscriber, || {
        let runtime = ActionRuntime::default();
        let plugin = P {
            m: manifest("demo.plugin"),
            a: vec![],
        };
        assert!(block_on_once(runtime.register_plugin(&plugin)).is_err());
    });

    let levels = captured.levels.lock().unwrap().clone();
    assert!(
        levels.contains(&tracing::Level::ERROR),
        "注册失败应当有一条 error 日志，实际级别：{levels:?}"
    );
    let messages = captured.messages.lock().unwrap().clone();
    assert!(
        messages.iter().any(|line| line.contains("plugin registration failed")),
        "错误日志里没找到失败事件：{messages:?}"
    );
}

/// 在 `with_default` 的同步闭包里跑一个 async fn。
///
/// 不用 `#[tokio::test]`：那个宏已经把测试函数体包进执行器了，闭包里不能再
/// `block_on` 一次。所以这个用例是同步测试，运行时自己建。
fn block_on_once<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}
