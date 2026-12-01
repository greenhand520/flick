//! 目录体积统计。
//!
//! 主页与 `doctor` 都要报告磁盘占用；放在 `flick-data` 是因为它只做
//! 文件系统读取，不涉及任何业务规则（见设计文档 §8）。

use std::path::Path;

/// 目录总大小（字节）；读取失败的文件按 0 计，路径不存在返回 0。
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            total = total.saturating_add(dir_size(&entry.path()));
        } else {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 递归累加，缺失目录返回 0。
    #[test]
    fn dir_size_accumulates_nested_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::write(root.join("a.bin"), vec![0u8; 10]).unwrap();
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("nested").join("b.bin"), vec![0u8; 32]).unwrap();
        assert_eq!(dir_size(root), 42);
        assert_eq!(dir_size(&root.join("missing")), 0);
    }
}
