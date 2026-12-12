//! 重命名（同目录移动，原子命名）。
//!
//! 规则：先校验名字 → 目标已存在就**拒绝**（界面可以提示改成 `name (1)`）→
//! 用 `move_` 做同目录改名（同一文件系统上就是一次 `rename(2)`，原子）。

use gio::prelude::*;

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
    let file = gio::File::for_uri(uri);
    let parent = file
        .parent()
        .ok_or_else(|| OpError::new(OpErrorKind::Refused, "没有上级目录，不能重命名"))?;
    let from_name = file
        .basename()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if from_name == new_name {
        return Ok(Renamed {
            from_uri: uri.to_string(),
            to_uri: uri.to_string(),
            from_name,
            to_name: new_name.to_string(),
        });
    }
    let destination = parent.child(new_name);
    if destination.equal(&file) {
        // 大小写不敏感的文件系统上，"Readme" → "README" 只改大小写：
        // 走两次 move（先到临时名再回来）才安全。
        return renaming_only_case(&file, &destination, &from_name, new_name);
    }
    if destination.query_exists(gio::Cancellable::NONE) {
        return Err(OpError::new(
            OpErrorKind::AlreadyExists,
            format!("{new_name} 已经存在"),
        ));
    }
    file.move_(
        &destination,
        gio::FileCopyFlags::NONE,
        gio::Cancellable::NONE,
        None,
    )
    .map_err(|error| OpError::from_glib(&error))?;
    Ok(Renamed {
        from_uri: uri.to_string(),
        to_uri: destination.uri().to_string(),
        from_name,
        to_name: new_name.to_string(),
    })
}

/// 只改大小写：`Readme` → `README`。
///
/// 在大小写不敏感的文件系统上，目标"已存在"其实就是自己，直接 `move_` 会报
/// `Exists`；所以先改成一个临时名再改成目标名。
fn renaming_only_case(
    file: &gio::File,
    destination: &gio::File,
    from_name: &str,
    new_name: &str,
) -> Result<Renamed, OpError> {
    let Some(parent) = file.parent() else {
        return Err(OpError::new(OpErrorKind::Other, "没有上级目录"));
    };
    let temporary = parent.child(format!(".mojia-rename-{}", std::process::id()));
    file.move_(
        &temporary,
        gio::FileCopyFlags::NONE,
        gio::Cancellable::NONE,
        None,
    )
    .map_err(|error| OpError::from_glib(&error))?;
    temporary
        .move_(
            destination,
            gio::FileCopyFlags::NONE,
            gio::Cancellable::NONE,
            None,
        )
        .map_err(|error| OpError::from_glib(&error))?;
    Ok(Renamed {
        from_uri: file.uri().to_string(),
        to_uri: destination.uri().to_string(),
        from_name: from_name.to_string(),
        to_name: new_name.to_string(),
    })
}

/// [`rename_now`] 的异步版。
pub async fn rename(uri: String, new_name: String) -> Result<Renamed, OpError> {
    gio::spawn_blocking(move || rename_now(&uri, &new_name))
        .await
        .unwrap_or_else(|payload| Err(super::error::panic_error(payload)))
}

/// 把 `uri` 挪回 `original_uri`（撤销重命名用；目标存在时报错）。
///
/// # Errors
///
/// 目标已存在、源不存在、没权限。
pub fn rename_back_now(from_uri: &str, original_uri: &str) -> Result<(), OpError> {
    let file = gio::File::for_uri(from_uri);
    let destination = gio::File::for_uri(original_uri);
    if destination.query_exists(gio::Cancellable::NONE) {
        return Err(OpError::new(OpErrorKind::AlreadyExists, "原名已被占用"));
    }
    file.move_(
        &destination,
        gio::FileCopyFlags::NONE,
        gio::Cancellable::NONE,
        None,
    )
    .map_err(|error| OpError::from_glib(&error))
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
