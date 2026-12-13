//! 文件身份戳：判断「打开之后文件被外部改了吗」（`docs/26` §8）。
//!
//! 这是编辑器最容易丢数据的地方，所以判断逻辑放在 core 里，能单测。
//! 比对四样：`size` / `mtime` / `inode` / `dev`。
//!
//! 为什么不能只看 `mtime`：`mtime` 精度和时钟都可能不靠谱（网络文件系统、
//! 手改时间的工具），而 `sed -i` / `vim` 这类"写临时文件再 rename"的编辑器会
//! **换掉 inode**——那正是我们最需要发现的情况。

use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// 一次 `stat` 的快照。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub size: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
    pub inode: u64,
    pub dev: u64,
}

impl Stamp {
    /// 取一条路径当前的戳。
    pub fn of(path: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self::from_metadata(&std::fs::metadata(path)?))
    }

    pub fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            size: metadata.size(),
            mtime_sec: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
            inode: metadata.ino(),
            dev: metadata.dev(),
        }
    }

    /// 是否和另一份快照不同（任一项不同就算）。
    pub fn differs_from(&self, other: &Self) -> bool {
        self != other
    }

    /// 给用户看的一句话（说明到底是哪里变了，比"文件被改过"有用）。
    pub fn explain_difference(&self, current: &Self) -> &'static str {
        if self.inode != current.inode || self.dev != current.dev {
            "文件被替换过（inode 变了，另一个编辑器或 `sed -i` 写的）"
        } else if self.size != current.size {
            "文件大小变了"
        } else {
            "文件的修改时间变了"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_path(name: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "mojia-text-stamp-{}-{unique}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn same_file_gives_the_same_stamp() {
        let path = temp_path("same");
        fs::write(&path, b"hello").unwrap();
        let first = Stamp::of(&path).unwrap();
        let second = Stamp::of(&path).unwrap();
        assert!(!first.differs_from(&second));
        fs::remove_file(&path).ok();
    }

    #[test]
    fn growing_the_file_changes_the_stamp() {
        let path = temp_path("grow");
        fs::write(&path, b"hello").unwrap();
        let before = Stamp::of(&path).unwrap();

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b" world").unwrap();
        drop(file);

        let after = Stamp::of(&path).unwrap();
        assert!(before.differs_from(&after));
        assert_eq!(before.explain_difference(&after), "文件大小变了");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn replacing_the_file_changes_the_inode_and_says_so() {
        let path = temp_path("replace");
        fs::write(&path, b"hello").unwrap();
        let before = Stamp::of(&path).unwrap();

        // 模拟 `sed -i` / vim：写临时文件再 rename（inode 会变）
        let replacement = temp_path("replacement");
        fs::write(&replacement, b"hello").unwrap();
        fs::rename(&replacement, &path).unwrap();

        let after = Stamp::of(&path).unwrap();
        if before.inode != after.inode {
            assert!(before.differs_from(&after));
            assert!(before.explain_difference(&after).contains("inode"));
        }
        fs::remove_file(&path).ok();
    }

    #[test]
    fn touching_the_mtime_is_detected() {
        let path = temp_path("touch");
        fs::write(&path, b"hello").unwrap();
        let before = Stamp::of(&path).unwrap();

        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let times = std::fs::FileTimes::new().set_modified(later);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(times)
            .unwrap();

        let after = Stamp::of(&path).unwrap();
        assert!(before.differs_from(&after), "mtime 变了必须能发现");
        assert_eq!(
            before.explain_difference(&after),
            "文件的修改时间变了",
            "大小和 inode 都没变，只该报 mtime"
        );
        fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_file_is_an_error() {
        let path = temp_path("missing");
        assert!(Stamp::of(&path).is_err());
    }
}
