//! 自定义图标文件管理：拷入 `<data_dir>/icons/`，按条目 id 命名。
//!
//! 自定义图标来自用户用文件选择器挑的图片（普通图片或 SVG）。为避免
//! 引用外部路径失效（源文件被移动/删除），挑选结果立即拷贝进插件自己的
//! 数据目录；数据模型里只存相对 `icons/` 的文件名，换目录不断链。
//!
//! 没有数据目录（无宿主/单测）时拷贝不可用，管理界面应把图标选择禁用或
//! 提示不可用。

use std::path::{Path, PathBuf};

/// 图标文件相对插件数据目录的子目录名。
pub const ICONS_DIR: &str = "icons";

/// 允许拷入的图标扩展名（小写）。
const ALLOWED_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg"];

/// 单文件大小上限：8 MiB。
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;

/// `<data_dir>/icons` 目录；无数据目录时为 `None`。
pub fn icons_dir(data_dir: Option<&Path>) -> Option<PathBuf> {
    data_dir.map(|dir| dir.join(ICONS_DIR))
}

/// 扩展名是否受支持。
pub fn is_allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| ALLOWED_EXTENSIONS.contains(&ext.as_str()))
}

/// 把选中的图标文件拷进 icons 目录，返回相对 `icons/` 的文件名。
///
/// 目标名 `<条目 id>.<原扩展名>`，覆盖旧文件（同一 id 只有一份图标）。
/// 源文件过大或扩展名不支持时返回错误文案（供界面提示）。
pub fn copy_icon(
    icons_dir: &Path,
    entry_id: &str,
    source: &Path,
) -> Result<String, String> {
    if !is_allowed_extension(source) {
        return Err("只支持 png/jpg/gif/webp/bmp/ico/svg 图标文件".to_string());
    }
    let metadata = std::fs::metadata(source)
        .map_err(|error| format!("读取图标文件失败：{error}"))?;
    if metadata.len() > MAX_FILE_SIZE {
        return Err("图标文件超过 8 MiB 上限".to_string());
    }
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string());
    let file_name = format!("{entry_id}.{extension}");
    std::fs::create_dir_all(icons_dir)
        .map_err(|error| format!("创建图标目录失败：{error}"))?;
    std::fs::copy(source, icons_dir.join(&file_name))
        .map_err(|error| format!("拷贝图标失败：{error}"))?;
    Ok(file_name)
}

/// 删除条目的自定义图标文件（存在即删，不存在忽略）。
pub fn remove_icon(icons_dir: &Path, file: &str) {
    // file 来自内部数据，仍防御一下路径逃逸。
    let name = Path::new(file).file_name().map(std::borrow::ToOwned::to_owned);
    if let Some(name) = name {
        let _ = std::fs::remove_file(icons_dir.join(name));
    }
}

/// 自定义图标在文件系统上的绝对路径。
pub fn icon_path(icons_dir: &Path, file: &str) -> PathBuf {
    icons_dir.join(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flick-web-favorite-icons-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn extension_check() {
        assert!(is_allowed_extension(Path::new("/a/b.svg")));
        assert!(is_allowed_extension(Path::new("/a/b.PNG")));
        assert!(!is_allowed_extension(Path::new("/a/b.exe")));
        assert!(!is_allowed_extension(Path::new("/a/b")));
    }

    #[test]
    fn copy_and_remove_icon() {
        let dir = temp_dir("copy");
        let source = dir.parent().unwrap().join("source-icon.svg");
        std::fs::write(&source, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").expect("写源文件");
        let file = copy_icon(&dir, "google", &source).expect("拷贝成功");
        assert_eq!(file, "google.svg");
        assert!(dir.join(&file).exists());
        // 不支持的扩展名被拒绝。
        let bad = dir.parent().unwrap().join("source.exe");
        std::fs::write(&bad, b"MZ").expect("写坏文件");
        assert!(copy_icon(&dir, "google", &bad).is_err());
        remove_icon(&dir, &file);
        assert!(!dir.join(&file).exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&bad);
    }
}
