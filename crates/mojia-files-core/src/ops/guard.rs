//! 守卫：哪些东西**绝对不许**删除/移动。
//!
//! 规则来自 `docs/20` §6.1 的"整树预检"：根目录、家目录本体、系统目录本体一律拒绝；
//! 它们**内部**的普通文件不受影响（否则就没法整理 `/usr/local/share/foo` 了）。

use std::path::{Component, Path, PathBuf};

use super::error::{OpError, OpErrorKind};

/// 系统目录本体：只拒绝"这一层"，不拒绝里面。
const SYSTEM_ROOTS: [&str; 11] = [
    "/boot", "/etc", "/usr", "/var", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/proc", "/sys",
];

/// 把一个 URI 解析成"可以安全检查的绝对路径"。
///
/// 校验失败（不是本地路径、相对路径、含 `..`）一律拒绝 —— 宁可让用户多点一次，
/// 也不要在 `..` 上做猜测。
pub fn removable_path(uri: &str) -> Result<PathBuf, OpError> {
    let (path, _host) = glib::filename_from_uri(uri)
        .map_err(|error| OpError::new(OpErrorKind::Refused, format!("不是本地路径：{error}")))?;
    if !path.is_absolute() {
        return Err(OpError::new(OpErrorKind::Refused, "只处理绝对路径"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(OpError::new(OpErrorKind::Refused, "路径里不许有 `..`"));
    }
    Ok(path)
}

/// 拒绝删除/移动的危险目标。
///
/// # Errors
///
/// 根目录、家目录本体、系统目录本体、过浅的路径（如 `/tmp` 之外的单层目录）、
/// 非本地路径、含 `..` 的路径。
pub fn assert_removable(uri: &str) -> Result<PathBuf, OpError> {
    let path = removable_path(uri)?;
    if path == Path::new("/") {
        return Err(refused("不能对文件系统根做操作"));
    }
    let home = glib::home_dir();
    if !home.as_os_str().is_empty() && path == home {
        return Err(refused("不能对主目录本身做操作"));
    }
    if SYSTEM_ROOTS.iter().any(|root| path == Path::new(root)) {
        return Err(refused(&format!("{} 是系统目录，拒绝操作", path.display())));
    }
    // 只有一层（`/tmp`、`/home`）的目录也不动：这类目录几乎总是别人挂载或系统划的。
    if path.parent() == Some(Path::new("/")) && path != home {
        return Err(refused(&format!("{} 是顶层目录，拒绝操作", path.display())));
    }
    Ok(path)
}

/// 移动/复制前的"祖先检查"：源是目标的祖先时拒绝（目标会被自己吞掉）。
///
/// # Errors
///
/// 两个路径有包含关系、或不是本地路径。
pub fn assert_not_ancestor(source_uri: &str, destination_uri: &str) -> Result<(), OpError> {
    let source = removable_path(source_uri)?;
    let destination = removable_path(destination_uri)?;
    if destination.starts_with(&source) {
        return Err(refused("目标在源目录里面，会把自己吞掉"));
    }
    Ok(())
}

fn refused(message: &str) -> OpError {
    OpError::new(OpErrorKind::Refused, message)
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::path::Path;

    fn uri(path: &Path) -> String {
        glib::filename_to_uri(path, None::<&str>)
            .unwrap()
            .to_string()
    }

    #[test]
    fn root_and_system_dirs_are_refused() {
        assert_eq!(
            assert_removable("file:///").unwrap_err().kind,
            OpErrorKind::Refused
        );
        for root in ["/etc", "/usr", "/boot"] {
            let error = assert_removable(&uri(Path::new(root))).expect_err(root);
            assert_eq!(error.kind, OpErrorKind::Refused, "{root}");
        }
    }

    #[test]
    fn home_itself_is_refused_but_its_children_are_not() {
        let home = glib::home_dir();
        assert_eq!(
            assert_removable(&uri(&home)).unwrap_err().kind,
            OpErrorKind::Refused
        );
        let inside = home.join("tmp-test-item");
        assert!(assert_removable(&uri(&inside)).is_ok());
    }

    #[test]
    fn top_level_directories_are_refused() {
        let error = assert_removable(&uri(Path::new("/tmp"))).unwrap_err();
        assert_eq!(error.kind, OpErrorKind::Refused);
    }

    #[test]
    fn deeper_paths_pass() {
        assert!(assert_removable(&uri(Path::new("/tmp/mojia-guard/x.txt"))).is_ok());
        assert!(assert_removable(&uri(Path::new("/usr/local/share/mojia/x"))).is_ok());
    }

    #[test]
    fn parent_components_are_refused() {
        let error = assert_removable("file:///tmp/../etc/passwd").unwrap_err();
        assert_eq!(error.kind, OpErrorKind::Refused);
        let (path, _) = glib::filename_from_uri("file:///tmp/../etc/passwd").expect("能解析");
        let _ = path;
    }

    #[test]
    fn ancestors_are_detected() {
        let dir = uri(Path::new("/tmp/mojia-guard/dir"));
        let inside = uri(Path::new("/tmp/mojia-guard/dir/sub"));
        assert!(assert_not_ancestor(&dir, &inside).is_err());
        assert!(assert_not_ancestor(&inside, &dir).is_ok());
    }

    #[test]
    fn remote_uris_are_refused() {
        let error = assert_removable("smb://nas/share/file").unwrap_err();
        assert_eq!(error.kind, OpErrorKind::Refused);
    }
}
