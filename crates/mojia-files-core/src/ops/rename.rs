//! 重命名（同目录移动，原子命名）。
//!
//! 规则：先校验名字 → 目标已存在就**拒绝**（界面可以提示改成 `name (1)`）→
//! 用 `move_` 做同目录改名（同一文件系统上就是一次 `rename(2)`，原子）。

use super::error::{OpError, OpErrorKind};
use super::guard::removable_path;
use super::names::validate_name;

/// 一次成功重命名的结果（撤销日志要用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    /// 原来的 URI。
    pub from_uri: String,
    /// 新的 URI。
    pub to_uri: String,
    /// 原来的名字。
    pub from_name: String,
    /// 新的名字。
    pub to_name: String,
}

/// 把 `uri` 重命名为 `new_name`（同目录）。
///
/// # Errors
///
/// 名字不合法、目标已存在（大小写不同的同一次改名除外）、没权限、源不存在。
pub fn rename_now(uri: &str, new_name: &str) -> Result<Renamed, OpError> {
    let new_name = validate_name(new_name)?;
    removable_path(uri)?;
    let from_name = crate::fs::address_of(uri)
        .ok()
        .and_then(|address| address.path.name().map(str::to_string))
        .unwrap_or_default();
    if from_name == new_name {
        return Ok(Renamed {
            from_uri: uri.to_string(),
            to_uri: uri.to_string(),
            from_name,
            to_name: new_name.to_string(),
        });
    }
    let parent_uri = crate::fs::address_of(uri)
        .ok()
        .and_then(|address| {
            address
                .path
                .parent()
                .map(|parent| crate::fs::uri_of(&address.spec, &parent))
        })
        .ok_or_else(|| OpError::new(OpErrorKind::Refused, "没有上级目录，不能重命名"))?;
    let destination_uri = crate::fs::join(&parent_uri, new_name).map_err(OpError::from_entry)?;

    // 大小写不敏感的文件系统上，"Readme" → "README" 在 VFS 看来目标已存在，
    // 但其实是同一个条目：先改成临时名再改回来。
    if uri.to_lowercase() == destination_uri.to_lowercase() {
        return renaming_only_case(uri, &parent_uri, &destination_uri, &from_name, new_name);
    }
    if crate::fs::exists_strict(&destination_uri).map_err(OpError::from_entry)? {
        return Err(OpError::new(
            OpErrorKind::AlreadyExists,
            format!("{new_name} 已经存在"),
        ));
    }
    crate::fs::shared()
        .and_then(|fs| fs.rename(uri, &destination_uri))
        .map_err(OpError::from_entry)?;
    Ok(Renamed {
        from_uri: uri.to_string(),
        to_uri: destination_uri,
        from_name,
        to_name: new_name.to_string(),
    })
}

/// 只改大小写：`Readme` → `README`。
fn renaming_only_case(
    uri: &str,
    parent_uri: &str,
    destination_uri: &str,
    from_name: &str,
    new_name: &str,
) -> Result<Renamed, OpError> {
    let temporary_uri =
        crate::fs::join(parent_uri, &format!(".mojia-rename-{}", std::process::id()))
            .map_err(OpError::from_entry)?;
    let fs = crate::fs::shared().map_err(OpError::from_entry)?;
    fs.rename(uri, &temporary_uri)
        .map_err(OpError::from_entry)?;
    fs.rename(&temporary_uri, destination_uri)
        .map_err(OpError::from_entry)?;
    Ok(Renamed {
        from_uri: uri.to_string(),
        to_uri: destination_uri.to_string(),
        from_name: from_name.to_string(),
        to_name: new_name.to_string(),
    })
}

/// [`rename_now`] 的异步版。
pub async fn rename(uri: String, new_name: String) -> Result<Renamed, OpError> {
    super::run_blocking(move || rename_now(&uri, &new_name)).await
}

/// 把 `uri` 挪回 `original_uri`（撤销重命名用；目标存在时报错）。
///
/// # Errors
///
/// 目标已存在、源不存在、没权限。
pub fn rename_back_now(from_uri: &str, original_uri: &str) -> Result<(), OpError> {
    if crate::fs::exists_strict(original_uri).map_err(OpError::from_entry)? {
        return Err(OpError::new(OpErrorKind::AlreadyExists, "原名已被占用"));
    }
    crate::fs::shared()
        .and_then(|fs| fs.rename(from_uri, original_uri))
        .map_err(OpError::from_entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-rename-{}-{}-{tag}",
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
    fn renames_a_file() {
        let dir = TempDir::new("file");
        std::fs::write(dir.0.join("old.txt"), b"hello").expect("写");
        let renamed = rename_now(&dir.uri_of("old.txt"), "new.txt").expect("应当成功");
        assert_eq!(renamed.to_name, "new.txt");
        assert_eq!(renamed.from_name, "old.txt");
        assert!(!dir.0.join("old.txt").exists());
        assert_eq!(std::fs::read(dir.0.join("new.txt")).expect("读"), b"hello");
    }

    #[test]
    fn refuses_to_overwrite() {
        let dir = TempDir::new("conflict");
        std::fs::write(dir.0.join("a.txt"), b"a").expect("写");
        std::fs::write(dir.0.join("b.txt"), b"b").expect("写");
        let error = rename_now(&dir.uri_of("a.txt"), "b.txt").expect_err("应当拒绝");
        assert_eq!(error.kind, OpErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read(dir.0.join("b.txt")).expect("读"),
            b"b",
            "目标没被覆盖"
        );
    }

    #[test]
    fn refuses_bad_names() {
        let dir = TempDir::new("bad");
        std::fs::write(dir.0.join("a.txt"), b"a").expect("写");
        assert_eq!(
            rename_now(&dir.uri_of("a.txt"), "../escape")
                .unwrap_err()
                .kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(
            rename_now(&dir.uri_of("a.txt"), "  ").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
    }

    #[test]
    fn same_name_is_a_no_op() {
        let dir = TempDir::new("same");
        std::fs::write(dir.0.join("a.txt"), b"a").expect("写");
        let renamed = rename_now(&dir.uri_of("a.txt"), "a.txt").expect("应当成功");
        assert_eq!(renamed.to_uri, renamed.from_uri);
    }

    #[test]
    fn rename_back_undoes_it() {
        let dir = TempDir::new("undo");
        std::fs::write(dir.0.join("old.txt"), b"x").expect("写");
        let renamed = rename_now(&dir.uri_of("old.txt"), "new.txt").expect("应当成功");
        rename_back_now(&renamed.to_uri, &renamed.from_uri).expect("应当能改回");
        assert!(dir.0.join("old.txt").exists());
        assert!(!dir.0.join("new.txt").exists());
    }
}
