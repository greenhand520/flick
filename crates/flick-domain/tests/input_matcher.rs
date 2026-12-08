use flick_domain::{ActionDescriptor, ActionId, ConcurrencyPolicy, FileMatchType, InputMatcher};

#[test]
fn descriptor_defaults_to_empty_input_matchers() {
    let d = ActionDescriptor::new(
        ActionId::from_static("demo.x"),
        "X",
        vec!["x".into()],
        ConcurrencyPolicy::Parallel,
    );
    assert!(d.input_matchers.is_empty());
}

#[test]
fn input_matcher_serde_tags_by_type() {
    let m = InputMatcher::Over {
        label: "百度一下".into(),
        exclude: None,
        min_length: None,
        max_length: None,
    };
    let json = serde_json::to_string(&m).unwrap();
    assert!(json.contains("\"type\":\"over\""), "got {json}");
    assert!(json.contains("\"label\":\"百度一下\""), "got {json}");

    let files = InputMatcher::Files {
        label: "图片处理".into(),
        file_type: Some(FileMatchType::File),
        extensions: vec!["png".into()],
        match_pattern: None,
        min_length: None,
        max_length: None,
    };
    let json = serde_json::to_string(&files).unwrap();
    assert!(json.contains("\"type\":\"files\""), "got {json}");
    assert!(json.contains("\"file_type\":\"file\""), "got {json}");
    assert!(json.contains("\"extensions\":[\"png\"]"), "got {json}");
    let back: InputMatcher = serde_json::from_str(&json).unwrap();
    assert_eq!(back, files);
}

#[test]
fn files_match_field_renames_to_match_in_json() {
    let files = InputMatcher::Files {
        label: "x".into(),
        file_type: None,
        extensions: vec![],
        match_pattern: Some("/\\.png$/i".into()),
        min_length: None,
        max_length: None,
    };
    let json = serde_json::to_string(&files).unwrap();
    assert!(json.contains("\"match\":\"/\\\\.png$/i\""), "got {json}");
    let back: InputMatcher = serde_json::from_str(&json).unwrap();
    assert_eq!(back, files);
}
