//! 永久删除（`Shift+Delete` / 清空回收站）。
//!
//! 这是一条**不可撤销**的路径，所以守卫最严：根、家目录本体、系统目录本体、
//! 顶层目录一律拒绝（规则在 [`super::guard`]）。

use super::error::OpError;
use super::guard::assert_removable;
use super::trash::TrashReport;

/// 逐项永久删除，返回与回收站一样的报告结构（便于状态栏统一文案）。
pub fn delete_items_now(uris: &[String]) -> TrashReport {
    let mut report = TrashReport::default();
    for uri in uris {
        match delete_one(uri) {
            Ok(()) => report.trashed.push(super::trash::Trashed {
                original_uri: uri.clone(),
                original_path: String::new(),
                deletion_date: 0,
            }),
            Err(error) => report.failed.push((uri.clone(), error)),
        }
    }
    report
}

/// [`delete_items_now`] 的异步版。
pub async fn delete_items(uris: Vec<String>) -> TrashReport {
    super::run_blocking(move || Ok(delete_items_now(&uris)))
        .await
        .unwrap_or_else(|error| TrashReport {
            trashed: Vec::new(),
            failed: vec![(String::new(), error)],
        })
}

fn delete_one(uri: &str) -> Result<(), OpError> {
    assert_removable(uri)?;
    remove_tree_now(uri)
}

/// 递归删除一个文件/目录（**不跟随符号链接**：链接只删链接本身）。
///
/// 为什么不用"后端一把梭"：VFS 的 `delete` 只删**空**目录，递归是调用方的事
/// （后端偷偷展开会让人无法取消、也无法逐条报错）。这里用显式栈做后序遍历，
/// 避免深目录把递归栈打爆。
///
/// # Errors
///
/// 没权限、目录不可读。
pub fn remove_tree_now(uri: &str) -> Result<(), OpError> {
    let fs = crate::fs::shared().map_err(OpError::from_entry)?;
    let mut dirs: Vec<String> = Vec::new();
    let mut stack: Vec<String> = vec![uri.to_string()];
    while let Some(current) = stack.pop() {
        let info = fs
            .info_with(&current, mojia_vfs::AttrSet::KIND)
            .map_err(OpError::from_entry)?;
        if info.kind.is_dir() {
            dirs.push(current.clone());
            let rows = fs.list(&current).map_err(OpError::from_entry)?;
            for row in rows {
                let child = crate::fs::join(&current, &row.name).map_err(OpError::from_entry)?;
                stack.push(child);
            }
        } else {
            fs.delete(&current).map_err(OpError::from_entry)?;
        }
    }
    // 后序：先访问的目录最后删（子目录已经在它前面删掉了）。
    for dir in dirs.iter().rev() {
        fs.delete(dir).map_err(OpError::from_entry)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-delete-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&path).expect("建临时目录");
            Self(path)
        }

        fn uri_of(&self, name: &str) -> String {
            glib::filename_to_uri(self.0.join(name), None::<&str>)
                .unwrap()
                .to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn deletes_a_file_and_a_tree() {
        let dir = TempDir::new("plain");
        std::fs::write(dir.0.join("gone.txt"), b"x").expect("写");
        std::fs::create_dir(dir.0.join("tree")).expect("建目录");
        std::fs::write(dir.0.join("tree/inner.txt"), b"x").expect("写");

        let report = delete_items_now(&[dir.uri_of("gone.txt"), dir.uri_of("tree")]);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.trashed.len(), 2);
        assert!(!dir.0.join("gone.txt").exists());
        assert!(!dir.0.join("tree").exists());
    }

    #[test]
    fn refuses_dangerous_targets() {
        let report = delete_items_now(&["file:///".to_string(), "file:///etc".to_string()]);
        assert_eq!(report.trashed.len(), 0);
        assert_eq!(report.failed.len(), 2);
        assert!(std::path::Path::new("/etc").exists());
    }

    #[test]
    fn missing_file_is_reported_not_panicked() {
        let dir = TempDir::new("missing");
        let report = delete_items_now(&[dir.uri_of("nope.txt")]);
        assert_eq!(report.failed.len(), 1);
    }
}
