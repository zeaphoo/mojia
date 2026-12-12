//! 新建文件夹（F2 只做这一种"新建"；空文件/模板在 F3）。

use super::error::{OpError, OpErrorKind};
use super::guard::removable_path;
use super::names::{next_free_name, validate_name};

/// 在 `parent_uri` 下建一个文件夹，返回新目录的 URI。
///
/// 名字冲突时自动取 `name (1)`（与往桌面拖一个同名目录的手感一致）。
///
/// # Errors
///
/// 名字不合法、父目录不可写、父目录不是本地路径。
pub fn create_folder_now(parent_uri: &str, name: &str) -> Result<String, OpError> {
    let name = validate_name(name)?;
    // 只做"本地父目录"：远程父目录要先挂载，那是 F5 的事，这里明确报错而不是猜。
    removable_path(parent_uri)?;
    let free = next_free_name(parent_uri, name)?;
    let folder_uri = crate::fs::join(parent_uri, &free).map_err(OpError::from_entry)?;
    crate::fs::shared()
        .and_then(|fs| fs.mkdir(&folder_uri))
        .map_err(|error| {
            if error.kind == crate::entry::EntryErrorKind::Other && error.message.contains("已存在")
            {
                OpError::new(OpErrorKind::AlreadyExists, format!("{free} 已存在"))
            } else {
                OpError::from_entry(error)
            }
        })?;
    Ok(folder_uri)
}

/// [`create_folder_now`] 的异步版（`gio` 线程池里跑，主循环不等）。
pub async fn create_folder(parent_uri: String, name: String) -> Result<String, OpError> {
    super::run_blocking(move || create_folder_now(&parent_uri, &name)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-create-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&path).expect("建临时目录");
            Self(path)
        }

        fn uri(&self) -> String {
            glib::filename_to_uri(&self.0, None::<&str>)
                .map(|uri| uri.to_string())
                .unwrap_or_default()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_a_folder_in_a_temp_dir() {
        let dir = TempDir::new("plain");
        let uri = create_folder_now(&dir.uri(), "新建文件夹").expect("应当建成");
        let path = glib::filename_from_uri(&uri).expect("能解析").0;
        assert!(path.is_dir(), "{} 应当存在", path.display());
    }

    #[test]
    fn a_taken_name_gets_a_counter() {
        let dir = TempDir::new("conflict");
        std::fs::create_dir(dir.0.join("docs")).expect("先建一个");
        let uri = create_folder_now(&dir.uri(), "docs").expect("应当建成");
        let path = glib::filename_from_uri(&uri).expect("能解析").0;
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("docs (1)"));
    }

    #[test]
    fn invalid_names_are_refused() {
        let dir = TempDir::new("invalid");
        let error = create_folder_now(&dir.uri(), "a/b").expect_err("应当拒绝");
        assert_eq!(error.kind, OpErrorKind::InvalidName);
    }
}
