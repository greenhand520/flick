//! `.flick_theme` 主题包的扫描、加载、示例生成与导入。

use std::fs;
use std::path::{Path, PathBuf};

use flick_domain::theme::{ThemeOption, ThemePack, ThemePalette, ThemeRadii};
use serde::{Deserialize, Serialize};

/// 主题文件扩展名（不带点）。
pub const THEME_EXTENSION: &str = "flick_theme";
/// 内置默认主题 id；该 id 永远对应代码内置色板，不对应文件。
pub const DEFAULT_THEME_ID: &str = "gnome";
/// 首次启动写入的示例主题 id。
pub const EXAMPLE_THEME_ID: &str = "example";

/// 主题库错误。
#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    /// 文件读写失败。
    #[error("io error at {path}: {source}")]
    Io {
        /// 出错路径。
        path: String,
        /// 底层错误。
        source: std::io::Error,
    },
    /// TOML 解析失败或 name 为空。
    #[error("theme parse error at {path}: {message}")]
    Parse {
        /// 出错路径。
        path: String,
        /// 错误说明。
        message: String,
    },
    /// 文件名为空或非法。
    #[error("theme file name is invalid")]
    InvalidName,
    /// 扩展名不是 `.flick_theme`。
    #[error("theme file extension must be .flick_theme")]
    InvalidExtension,
}

/// 文件 DTO；`id` 不写进文件，由文件名决定。
#[derive(Debug, Serialize, Deserialize)]
struct ThemeFile {
    /// 展示名。
    name: String,
    /// 圆角。
    radii: ThemeRadii,
    /// 暗色。
    dark: ThemePalette,
    /// 亮色。
    light: ThemePalette,
}

impl ThemeFile {
    /// 从主题包生成文件 DTO。
    fn from_pack(pack: &ThemePack) -> Self {
        Self {
            name: pack.name.clone(),
            radii: pack.radii,
            dark: pack.dark,
            light: pack.light,
        }
    }

    /// 转成带 id 的主题包。
    fn into_pack(self, id: &str) -> ThemePack {
        ThemePack {
            id: id.to_string(),
            name: self.name,
            radii: self.radii,
            dark: self.dark,
            light: self.light,
        }
    }
}

/// 基于目录的主题库；不缓存文件内容。
#[derive(Debug, Clone)]
pub struct ThemeLibrary {
    dir: PathBuf,
}

impl ThemeLibrary {
    /// 创建主题库（不创建目录）。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 主题目录。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 某主题 id 对应的文件路径。
    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.{THEME_EXTENSION}"))
    }

    /// 确保主题目录存在。
    pub fn ensure_dir(&self) -> Result<(), ThemeError> {
        fs::create_dir_all(&self.dir).map_err(|source| ThemeError::Io {
            path: self.dir.display().to_string(),
            source,
        })
    }

    /// 首次启动写入 `example.flick_theme`；已存在时绝不覆盖，也绝不写 `gnome.flick_theme`。
    pub fn ensure_example(&self) -> Result<(), ThemeError> {
        self.ensure_dir()?;
        let path = self.path(EXAMPLE_THEME_ID);
        if path.exists() {
            return Ok(());
        }
        let mut pack = ThemePack::builtin_gnome();
        pack.id = EXAMPLE_THEME_ID.to_string();
        pack.name = "Example".to_string();
        let text = toml::to_string_pretty(&ThemeFile::from_pack(&pack)).map_err(|error| {
            ThemeError::Parse {
                path: path.display().to_string(),
                message: error.to_string(),
            }
        })?;
        fs::write(&path, text).map_err(|source| ThemeError::Io {
            path: path.display().to_string(),
            source,
        })
    }

    /// 返回内置 `gnome` + 目录中合法主题，按 id 排序（gnome 固定第一）。
    pub fn options(&self) -> Vec<ThemeOption> {
        let mut options = vec![ThemeOption {
            id: DEFAULT_THEME_ID.to_string(),
            name: "GNOME".to_string(),
        }];
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return options;
        };
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some(THEME_EXTENSION) {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if id.is_empty() || id == DEFAULT_THEME_ID {
                if id == DEFAULT_THEME_ID {
                    tracing::warn!("ignoring reserved theme file gnome.flick_theme");
                }
                continue;
            }
            files.push(id.to_string());
        }
        files.sort();
        for id in files {
            match self.load(&id) {
                Ok(pack) => options.push(ThemeOption {
                    id,
                    name: pack.name,
                }),
                Err(error) => tracing::warn!(theme = %id, %error, "skipping invalid theme file"),
            }
        }
        options
    }

    /// 加载主题；`gnome` 永远返回内置主题。
    pub fn load(&self, id: &str) -> Result<ThemePack, ThemeError> {
        if id.is_empty() || id == DEFAULT_THEME_ID {
            return Ok(ThemePack::builtin_gnome());
        }
        let path = self.path(id);
        let text = fs::read_to_string(&path).map_err(|source| ThemeError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let file: ThemeFile = toml::from_str(&text).map_err(|error| ThemeError::Parse {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        if file.name.trim().is_empty() {
            return Err(ThemeError::Parse {
                path: path.display().to_string(),
                message: "theme name is empty".to_string(),
            });
        }
        Ok(file.into_pack(id))
    }

    /// 加载失败时回退内置 `gnome`。
    pub fn load_or_default(&self, id: &str) -> ThemePack {
        match self.load(id) {
            Ok(pack) => pack,
            Err(error) => {
                tracing::warn!(theme = %id, %error, "failed to load theme, fallback to gnome");
                ThemePack::builtin_gnome()
            }
        }
    }

    /// 导入一个 `.flick_theme` 文件；重名追加 `-2`、`-3`，绝不覆盖。
    pub fn import(&self, source: &Path) -> Result<ThemeOption, ThemeError> {
        self.ensure_dir()?;
        let extension_ok = source
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(THEME_EXTENSION));
        if !extension_ok {
            return Err(ThemeError::InvalidExtension);
        }
        let source_id = source
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .ok_or(ThemeError::InvalidName)?;
        let text = fs::read_to_string(source).map_err(|error| ThemeError::Io {
            path: source.display().to_string(),
            source: error,
        })?;
        let file: ThemeFile = toml::from_str(&text).map_err(|error| ThemeError::Parse {
            path: source.display().to_string(),
            message: error.to_string(),
        })?;
        if file.name.trim().is_empty() {
            return Err(ThemeError::Parse {
                path: source.display().to_string(),
                message: "theme name is empty".to_string(),
            });
        }
        let base = if source_id == DEFAULT_THEME_ID {
            DEFAULT_THEME_ID.to_string()
        } else {
            source_id.to_string()
        };
        let mut candidate = base.clone();
        let mut index = 2u32;
        while candidate == DEFAULT_THEME_ID || self.path(&candidate).exists() {
            candidate = format!("{base}-{index}");
            index += 1;
        }
        let target = self.path(&candidate);
        fs::copy(source, &target).map_err(|error| ThemeError::Io {
            path: target.display().to_string(),
            source: error,
        })?;
        Ok(ThemeOption {
            id: candidate,
            name: file.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, ThemeLibrary) {
        let dir = tempfile::tempdir().unwrap();
        let library = ThemeLibrary::new(dir.path().join("theme"));
        (dir, library)
    }

    #[test]
    fn ensure_example_writes_once_and_never_writes_gnome() {
        let (_dir, library) = library();
        library.ensure_example().unwrap();
        let example = library.path(EXAMPLE_THEME_ID);
        assert!(example.exists());
        assert!(!library.path(DEFAULT_THEME_ID).exists());

        std::fs::write(&example, "# user edit\n").unwrap();
        library.ensure_example().unwrap();
        assert_eq!(std::fs::read_to_string(&example).unwrap(), "# user edit\n");
    }

    #[test]
    fn options_lists_builtin_first_and_skips_gnome_file() {
        let (_dir, library) = library();
        library.ensure_example().unwrap();
        std::fs::write(library.path(DEFAULT_THEME_ID), "name = \"bad\"\n").unwrap();
        std::fs::write(
            library.path("zeta"),
            r##"name = "Zeta"
[radii]
panel = 13.0
card = 13.0
button = 10.0
input = 13.0
result = 13.0
[dark]
panel_bg = "#000000"
surface = "#010101"
text = "#FFFFFF"
text_muted = "#AAAAAA"
selected_bg = "#12345678"
selected_fg = "#FFFFFF"
hover_bg = "#FFFFFF14"
border = "#222222"
shadow = "#00000055"
nav_selected = "#010101"
accent = "#4C8DFF"
accent_fg = "#FFFFFF"
danger = "#E62D42"
success = "#34C759"
warning = "#F5B544"
chart_data = "#4C8DFF"
chart_cache = "#3FB950"
chart_tmp = "#D29922"
chart_body = "#8B5CF6"
[light]
panel_bg = "#FAFAFC"
surface = "#FFFFFF"
text = "#1C1B1F"
text_muted = "#5A5A66"
selected_bg = "#6750A429"
selected_fg = "#21005D"
hover_bg = "#0000000D"
border = "#E2E7EF"
shadow = "#00000033"
nav_selected = "#FFFFFF"
accent = "#4C8DFF"
accent_fg = "#FFFFFF"
danger = "#E62D42"
success = "#22A95E"
warning = "#D99114"
chart_data = "#2F6FE0"
chart_cache = "#2E9E43"
chart_tmp = "#B57B12"
chart_body = "#7145D6"
"##,
        )
        .unwrap();
        let ids: Vec<String> = library.options().into_iter().map(|item| item.id).collect();
        assert_eq!(
            ids,
            vec![
                "gnome".to_string(),
                "example".to_string(),
                "zeta".to_string()
            ]
        );
    }

    #[test]
    fn load_old_theme_uses_defaults_for_new_search_fields() {
        let (_dir, library) = library();
        library.ensure_dir().unwrap();
        let mut pack = ThemePack::builtin_gnome();
        pack.id = "old".to_string();
        pack.name = "Old".to_string();
        let full = toml::to_string_pretty(&ThemeFile::from_pack(&pack)).unwrap();
        // 模拟本次改动前生成的主题文件：没有搜索框 / 输入框 / 结果色字段。
        let old: String = full
            .lines()
            .filter(|line| {
                ![
                    "search_box_bg",
                    "search_box_border",
                    "input_bg",
                    "input_border",
                    "result_bg",
                    "result_border",
                ]
                .iter()
                .any(|key| line.trim_start().starts_with(&format!("{key} =")))
            })
            .map(|line| format!("{line}\n"))
            .collect();
        std::fs::write(library.path("old"), old).unwrap();

        let loaded = library.load("old").unwrap();
        assert_eq!(loaded.dark.search_box_bg.to_hex(), "#1C1C1F");
        assert_eq!(loaded.dark.search_box_border.to_hex(), "#2E2E32");
        assert_eq!(loaded.dark.input_bg.to_hex(), "#2E2E32");
        assert_eq!(loaded.dark.input_border.to_hex(), "#2E2E32");
        assert_eq!(loaded.dark.result_bg.to_hex(), "#2E2E32");
        assert_eq!(loaded.dark.result_border.to_hex(), "#2E2E32");
    }

    #[test]
    fn load_gnome_returns_builtin_even_if_file_exists() {
        let (_dir, library) = library();
        library.ensure_dir().unwrap();
        std::fs::write(library.path(DEFAULT_THEME_ID), "garbage").unwrap();
        let pack = library.load(DEFAULT_THEME_ID).unwrap();
        assert_eq!(pack.id, "gnome");
        assert_eq!(pack.name, "GNOME");
    }

    #[test]
    fn import_appends_suffix_and_rejects_wrong_extension() {
        let (dir, library) = library();
        library.ensure_example().unwrap();
        let source = dir.path().join("mine.flick_theme");
        std::fs::copy(library.path(EXAMPLE_THEME_ID), &source).unwrap();

        let first = library.import(&source).unwrap();
        assert_eq!(first.id, "mine");
        let second = library.import(&source).unwrap();
        assert_eq!(second.id, "mine-2");

        let bad = dir.path().join("mine.toml");
        std::fs::write(&bad, "name = \"bad\"\n").unwrap();
        assert!(matches!(
            library.import(&bad),
            Err(ThemeError::InvalidExtension)
        ));
    }

    #[test]
    fn import_cannot_take_reserved_gnome_id() {
        let (dir, library) = library();
        library.ensure_example().unwrap();
        let source = dir.path().join("gnome.flick_theme");
        std::fs::copy(library.path(EXAMPLE_THEME_ID), &source).unwrap();
        let option = library.import(&source).unwrap();
        assert_eq!(option.id, "gnome-2");
    }
}
