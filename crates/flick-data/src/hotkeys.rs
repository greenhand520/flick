//! 快捷键绑定的文件持久化。
//!
//! 绑定存于 `<data>/hotkeys.json`。文件只保存「稳定目标」，不参与设置系统
//! 的 revision 机制：快捷键数量少、更新频率低，独立文件比塞进
//! `core.sqlite3` 更简单，也不受设置 schema 的枚举限制。

use std::fs;
use std::path::{Path, PathBuf};

use flick_domain::HotkeyBinding;

use crate::error::DataError;
use crate::paths::DataDirectories;

/// 快捷键绑定存储。
pub struct HotkeyStore {
    path: PathBuf,
}

impl HotkeyStore {
    /// 使用数据根下的 `hotkeys.json`。
    pub fn new(dirs: &DataDirectories) -> Self {
        Self {
            path: dirs.data_root().join("hotkeys.json"),
        }
    }

    /// 使用显式文件路径（测试用）。
    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// 文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取全部绑定；文件不存在时返回空列表。
    pub fn load(&self) -> Result<Vec<HotkeyBinding>, DataError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(DataError::Io(error)),
        };
        serde_json::from_slice(&bytes)
            .map_err(|error| DataError::InvalidStored(format!("hotkeys.json: {error}")))
    }

    /// 覆盖写入全部绑定（先写临时文件再原子替换）。
    pub fn save(&self, bindings: &[HotkeyBinding]) -> Result<(), DataError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let payload = serde_json::to_vec_pretty(bindings)
            .map_err(|error| DataError::InvalidStored(format!("hotkeys.json: {error}")))?;
        let temp = self.path.with_extension("json.tmp");
        fs::write(&temp, &payload)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use flick_domain::{ActionId, InvocationTarget};

    fn binding(id: &str, shortcut: &str) -> HotkeyBinding {
        HotkeyBinding::new(
            id,
            shortcut,
            InvocationTarget::action(ActionId::from_static("flick.builtin.echo.v1.echo")),
            "Echo",
        )
        .unwrap()
    }

    #[test]
    fn missing_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = HotkeyStore::with_path(dir.path().join("hotkeys.json"));
        assert!(store.load().unwrap().is_empty());
    }

    #[test]
    fn save_then_load_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let store = HotkeyStore::with_path(dir.path().join("hotkeys.json"));
        let bindings = vec![binding("dev", "Ctrl+Alt+D"), binding("ocr", "Ctrl+Alt+O")];
        store.save(&bindings).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded, bindings);
        assert!(!dir.path().join("hotkeys.json.tmp").exists());
    }

    #[test]
    fn corrupt_file_is_reported_not_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hotkeys.json");
        fs::write(&path, b"{ not json").unwrap();
        let store = HotkeyStore::with_path(path);
        assert!(matches!(store.load(), Err(DataError::InvalidStored(_))));
    }
}
