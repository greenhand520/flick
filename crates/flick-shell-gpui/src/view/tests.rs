    use super::widgets::{
        desired_placeholder, estimated_label_width, is_raster_image_path, recent_tile_title,
        should_show_running_row, split_tile_title, split_title_by_range, tile_icon_size,
        visible_file_count,
    };
    use crate::theme;
    use flick_domain::{FileInput, SurfaceOpen};
    use std::path::Path;

    #[test]
    fn desired_placeholder_uses_opened_surface_or_default() {
        assert_eq!(desired_placeholder(None::<&SurfaceOpen>), "搜索");
        let open = SurfaceOpen {
            surface_id: "s".into(),
            session_id: flick_domain::SurfaceSessionId::new(),
            content: flick_domain::SurfaceContent {
                schema_version: flick_domain::SURFACE_SCHEMA_VERSION,
                title: None,
                body: Vec::new(),
            },
            needs_search: true,
            plugin_id: None,
            params: std::collections::BTreeMap::new(),
            from_plugin_id: None,
            from_surface_id: None,
            search_placeholder: Some("找文件…".into()),
        };
        assert_eq!(desired_placeholder(Some(&open)), "找文件…");
    }

    /// 整数设置项只在范围内才提交，越界与非法文本都丢弃。

    /// 步进控件在边界处停下，0 仍是合法值（「关闭」语义）。

    /// 快捷键捕获必须带修饰键，且归一化成 `Alt+Space` 这类规范形式。

    /// 手工输入的快捷键文本同样要求修饰键。

    /// Json 设置项要求能解析，纯文本不提交。

    /// Bool / Enum 由专用控件处理，文本通道一律返回 None。

    fn file(name: &str) -> FileInput {
        FileInput {
            uri: format!("file:///tmp/{name}"),
            display_name: name.into(),
            extension: name.rsplit_once('.').map(|(_, ext)| ext.to_string()),
            is_dir: false,
            mime: None,
        }
    }

    #[test]
    fn visible_file_count_shows_all_when_width_allows() {
        let files = vec![file("a.txt"), file("b.txt"), file("c.txt")];
        assert_eq!(visible_file_count(&files, 800.0), 3);
    }

    #[test]
    fn visible_file_count_keeps_first_and_reports_overflow() {
        let files = vec![
            file("a-very-long-file-name.txt"),
            file("b-very-long-file-name.txt"),
            file("c-very-long-file-name.txt"),
        ];
        assert_eq!(visible_file_count(&files, 120.0), 1);
    }

    #[test]
    fn estimated_label_width_treats_cjk_as_double_width() {
        assert!(estimated_label_width("截图.png") > estimated_label_width("ab.png"));
    }

    #[test]
    fn split_tile_title_keeps_short_name_on_one_line() {
        assert_eq!(
            split_tile_title("Firefox", 86.5),
            ("Firefox".to_string(), String::new())
        );
    }

    #[test]
    fn split_tile_title_splits_long_name_on_first_space() {
        assert_eq!(
            split_tile_title("Visual Studio Code", 86.5),
            ("Visual".to_string(), "Studio Code".to_string())
        );
    }

    #[test]
    fn split_tile_title_without_space_stays_on_first_line() {
        assert_eq!(
            split_tile_title("一个非常非常长的无空格标题", 40.0),
            ("一个非常非常长的无空格标题".to_string(), String::new())
        );
    }

    #[test]
    fn tile_icon_size_leaves_equal_padding_and_layer_gaps() {
        // 86.5 - 2*6(padding) - 2*2(layer gap) - 2*14(text) = 42.5
        assert!((tile_icon_size(86.5) - 42.5).abs() < 0.001);
        // 极端窄方块下图标不再继续压缩到不可见。
        assert_eq!(tile_icon_size(56.0), 16.0);
    }

    #[test]
    fn recent_tile_uses_action_title() {
        let entry = flick_domain::RecentEntry {
            action_id: flick_domain::ActionId::from_static("demo.a"),
            title: "A".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_icon: None,
            used_at_secs: 0,
        };
        assert_eq!(recent_tile_title(&entry), "A");
    }

    #[test]
    fn running_invocation_hides_result_rows() {
        assert!(should_show_running_row(Some(flick_domain::InvocationId::new())));
        assert!(!should_show_running_row(None));
    }

    #[test]
    fn raster_image_path_recognizes_common_bitmap_extensions() {
        assert!(is_raster_image_path(Path::new("/tmp/firefox.PNG")));
        assert!(is_raster_image_path(Path::new("/tmp/icon.jpeg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon.svg")));
        assert!(!is_raster_image_path(Path::new("/tmp/icon")));
    }

    #[test]
    fn split_title_by_range_splits_middle() {
        let split = split_title_by_range("系统信息面板", Some((2, 4)));
        assert_eq!(
            split,
            Some(("系统".to_string(), "信息".to_string(), "面板".to_string()))
        );
    }

    #[test]
    fn split_title_by_range_handles_prefix_and_suffix() {
        assert_eq!(
            split_title_by_range("abc", Some((0, 1))),
            Some((String::new(), "a".to_string(), "bc".to_string()))
        );
        assert_eq!(
            split_title_by_range("abc", Some((2, 3))),
            Some(("ab".to_string(), "c".to_string(), String::new()))
        );
    }

    #[test]
    fn split_title_by_range_rejects_invalid_ranges() {
        assert_eq!(split_title_by_range("abc", None), None);
        assert_eq!(split_title_by_range("abc", Some((1, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((2, 1))), None);
        assert_eq!(split_title_by_range("abc", Some((0, 4))), None);
        // 按字符而非字节切分：中文 2 个字符 = 6 字节，区间仍按字符计。
        assert_eq!(
            split_title_by_range("中文标题", Some((0, 2))),
            Some((String::new(), "中文".to_string(), "标题".to_string()))
        );
    }



#[test]
fn theme_tokens_expose_nav_and_accent() {
    let snapshot = flick_domain::theme::ThemeSnapshot::builtin(flick_domain::ThemeMode::Dark);
    let (ui, metrics) = theme::resolve(&snapshot);
    assert_eq!(ui.nav_selected, ui.surface);
    assert_eq!(ui.accent, flick_domain::theme::ThemeColor::rgb(53, 132, 228));
    assert_eq!(metrics.radius_input, 13.0);
    assert_eq!(metrics.radius_button, 10.0);
}
