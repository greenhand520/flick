//! 与线协议无关的共享数据结构。
//!
//! 所有搜索后端（GNOME LocalSearch3、Everything、未来其它系统）都把手上的
//! 结果归一化成 [`FileHit`]，前端（Provider 与 GUI）只认识 `FileHit`，
//! 因此换后端不影响前端。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::types::{FILE_MANAGER_TYPE_ID, FileType, OTHER_TYPE_ID, classify};

/// 一条文件命中。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileHit {
    /// 绝对路径；`None` 表示后端只给了一个打不开的资源（如纯 URI）。
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// 文件名（含扩展名）。
    pub name: String,
    /// 所在目录；`None` 表示未知。
    #[serde(default)]
    pub parent: Option<PathBuf>,
    /// 是否目录。
    #[serde(default)]
    pub is_dir: bool,
    /// 修改时间（Unix 秒）。
    #[serde(default)]
    pub modified: Option<i64>,
    /// 文件大小（字节）。
    #[serde(default)]
    pub size: Option<u64>,
    /// 后端给出的内容编码（本地后端恒为 UTF-8）。
    #[serde(default)]
    pub encoding: Option<String>,
    /// 后端置信度/相关度（越大越靠前），取值不限，只用于排序。
    #[serde(default)]
    pub relevance: f64,
}

impl FileHit {
    /// 由路径构造一条最小命中。
    pub fn from_path(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let parent = path.parent().map(std::path::Path::to_path_buf);
        Self {
            path: Some(path),
            name,
            parent,
            is_dir: false,
            modified: None,
            size: None,
            encoding: None,
            relevance: 0.0,
        }
    }

    /// 父目录的展示文本（回退到「未知位置」）。
    pub fn parent_label(&self) -> String {
        match &self.parent {
            Some(parent) => parent.display().to_string(),
            None => "未知位置".into(),
        }
    }

    /// 命中的筛选类型 id：文件夹恒为 `folder`，文件按扩展名查当前配置，
    /// 查不到时为 [`OTHER_TYPE_ID`]。
    pub fn type_id<'a>(&self, types: &'a [FileType]) -> &'a str {
        if self.is_dir {
            FILE_MANAGER_TYPE_ID
        } else {
            classify(&self.name, false, types).map_or(OTHER_TYPE_ID, |t| t.id.as_str())
        }
    }

    /// 是否属于某类型：`None` 表示「全部」；文件夹类型按 `is_dir` 判定。
    pub fn belongs_to(&self, file_type: Option<&FileType>) -> bool {
        match file_type {
            None => true,
            Some(file_type) if file_type.is_folder() => self.is_dir,
            Some(_) if self.is_dir => false,
            Some(file_type) => file_type.matches(&self.name),
        }
    }
}

/// 命中的粗分类（给图标 / 排序用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// 目录。
    Folder,
    /// 文档（Word / PDF / 文本）。
    Document,
    /// 表格。
    Spreadsheet,
    /// 演示文稿。
    Presentation,
    /// 图片。
    Image,
    /// 视频。
    Video,
    /// 音频。
    Audio,
    /// 压缩包。
    Archive,
    /// 源码 / 脚本。
    Code,
    /// 其它。
    Other,
}
