use flick_builtins_gui::plugin_page::{build_rows, RowKind};
use flick_domain::catalog::PluginContributions;
use flick_domain::descriptor::ActionMetadata;
use flick_domain::ActionId;

fn contributions() -> PluginContributions {
    PluginContributions {
        plugin_id: "demo.plugin".into(),
        name: "Demo".into(),
        version: "1.0.0".into(),
        author: "Tester".into(),
        actions: vec![ActionMetadata {
            id: ActionId::from_static("demo.plugin.action.one"),
            title: "One".into(),
            description: String::new(),
            keywords: Vec::new(),
            aliases: Vec::new(),
            category: None,
            icon: None,
            input_schema: flick_domain::InputSchema::empty(),
        }],
        ..PluginContributions::default()
    }
}

#[test]
fn rows_include_actions_with_ids() {
    let rows = build_rows(&contributions(), "");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, RowKind::Action);
    assert_eq!(rows[0].title, "One");
    assert_eq!(rows[0].subtitle.as_deref(), Some("demo.plugin.action.one"));
}

#[test]
fn empty_query_returns_all_rows_and_query_filters() {
    assert_eq!(build_rows(&contributions(), "").len(), 1);
    assert_eq!(build_rows(&contributions(), "one").len(), 1);
    assert_eq!(build_rows(&contributions(), "nomatch").len(), 0);
}
