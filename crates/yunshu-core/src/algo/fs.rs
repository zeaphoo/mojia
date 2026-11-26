//! Filesystem utilities.
//!
//! Mirrors librime's `rime/algo/fs.h`

use std::path::{Path, PathBuf};

/// Join path components.
pub fn join_path(base: &Path, component: &str) -> PathBuf {
    base.join(component)
}

/// Get the stem of a filename (without extension).
pub fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Get the extension of a filename.
pub fn extension(path: &Path) -> String {
    path.extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Check if a file exists.
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Check if a path is a directory.
pub fn is_directory(path: &Path) -> bool {
    path.is_dir()
}

/// Check if a path is a regular file.
pub fn is_regular_file(path: &Path) -> bool {
    path.is_file()
}

/// Check if two paths are equivalent (point to the same file).
pub fn equivalent(path1: &Path, path2: &Path) -> bool {
    match (path1.canonicalize(), path2.canonicalize()) {
        (Ok(p1), Ok(p2)) => p1 == p2,
        _ => path1 == path2,
    }
}

/// Get the last write time of a file as a timestamp.
pub fn last_write_time(path: &Path) -> Option<i64> {
    path.metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

/// Create a directory and all parent directories.
pub fn create_directories(path: &Path) -> bool {
    std::fs::create_dir_all(path).is_ok()
}

/// Remove a file.
pub fn remove_file(path: &Path) -> bool {
    std::fs::remove_file(path).is_ok()
}

/// Rename a file.
pub fn rename(from: &Path, to: &Path) -> bool {
    std::fs::rename(from, to).is_ok()
}

/// Copy a file.
pub fn copy(from: &Path, to: &Path) -> bool {
    std::fs::copy(from, to).is_ok()
}
