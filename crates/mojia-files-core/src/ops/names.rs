//! 名字：校验、拆扩展名、找下一个空闲名。
//!
//! "不覆盖"这条纪律的落点就在这里：所有会产生新名字的地方（新建、重命名、
//! 回收站还原、复制粘贴）都走 [`next_free_name`]。

use super::error::{OpError, OpErrorKind};

/// 单个文件名允许的最大字节数（ext4 是 255，按最保守的算）。
const MAX_NAME_BYTES: usize = 255;

/// 校验用户输入的名字。
///
/// # Errors
///
/// 空、`.` / `..`、含 `/` 或 NUL、超过 255 字节。
pub fn validate_name(name: &str) -> Result<&str, OpError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("名字不能为空"));
    }
    if name == "." || name == ".." {
        return Err(invalid("`.` 与 `..` 不能当文件名"));
    }
    if name.contains('/') || name.contains('\0') {
        return Err(invalid("名字里不能有 `/`"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(invalid("名字太长"));
    }
    Ok(name)
}

/// 拆成（主干, 扩展名）：`report.tar.gz` → (`report.tar`, `.gz`)；
/// 隐藏文件 `.bashrc` 当作整名（没有扩展名），这样 `next_free_name` 不会把它拆坏。
pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    }
}

/// 在 `folder_uri` 里找第一个空闲的名字：`name`、`name (1)`、`name (2)`……
///
/// # Errors
///
/// 名字不合法、或查不到目录（连目录都读不了，就别假装能放进去）。
pub fn next_free_name(folder_uri: &str, name: &str) -> Result<String, OpError> {
    let name = validate_name(name)?;
    if !exists(folder_uri, name)? {
        return Ok(name.to_string());
    }
    let (stem, extension) = split_extension(name);
    for index in 1..10_000 {
        let candidate = format!("{stem} ({index}){extension}");
        if !exists(folder_uri, &candidate)? {
            return Ok(candidate);
        }
    }
    Err(OpError::new(OpErrorKind::AlreadyExists, "找不到可用的名字"))
}

/// 目标是否已存在（一次查询，`NotFound` 当"不存在"）。
fn exists(folder_uri: &str, name: &str) -> Result<bool, OpError> {
    let uri = crate::fs::join(folder_uri, name).map_err(OpError::from_entry)?;
    crate::fs::exists_strict(&uri).map_err(OpError::from_entry)
}

fn invalid(message: &str) -> OpError {
    OpError::new(OpErrorKind::InvalidName, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-names-{}-{}-{tag}",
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
    fn names_are_validated() {
        assert_eq!(
            validate_name("  ").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(
            validate_name(".").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(
            validate_name("..").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(
            validate_name("a/b").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(
            validate_name(&"x".repeat(256)).unwrap_err().kind,
            OpErrorKind::InvalidName
        );
        assert_eq!(validate_name("  report.txt  ").unwrap(), "report.txt");
    }

    #[test]
    fn extensions_split_sensibly() {
        assert_eq!(split_extension("report.pdf"), ("report", ".pdf"));
        assert_eq!(split_extension("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_extension(".bashrc"), (".bashrc", ""));
        assert_eq!(split_extension("README"), ("README", ""));
    }

    #[test]
    fn free_names_get_a_counter_suffix() {
        let dir = TempDir::new("free");
        std::fs::write(dir.0.join("notes.txt"), b"x").expect("写");
        assert_eq!(
            next_free_name(&dir.uri(), "notes.txt").unwrap(),
            "notes (1).txt"
        );
        std::fs::write(dir.0.join("notes (1).txt"), b"x").expect("写");
        assert_eq!(
            next_free_name(&dir.uri(), "notes.txt").unwrap(),
            "notes (2).txt"
        );
        assert_eq!(
            next_free_name(&dir.uri(), "fresh.txt").unwrap(),
            "fresh.txt"
        );
    }

    #[test]
    fn hidden_files_keep_their_name_when_numbered() {
        let dir = TempDir::new("hidden");
        std::fs::write(dir.0.join(".bashrc"), b"x").expect("写");
        assert_eq!(
            next_free_name(&dir.uri(), ".bashrc").unwrap(),
            ".bashrc (1)"
        );
    }
}
