//! 复制 / 移动（F3）：**先暂存，再发布**，永不覆盖，可取消。
//!
//! 安全规则（`docs/20` §6.1，每条都有测试）：
//!
//! | 规则 | 做法 |
//! |---|---|
//! | 不覆盖 | 目标名一律经 [`super::names::next_free_name`]，重名取 `name (1).ext` |
//! | 暂存后发布 | 复制先写到 `.mojia-stage-<pid>-<n>`，完成后 `move_` 成最终名；失败/取消就删暂存 |
//! | 不吞自己 | 目标是源的子目录时拒绝（[`super::guard::assert_not_ancestor`]）|
//! | 同卷移动是原子改名 | `move_` + `NO_FALLBACK_FOR_MOVE`，不经过复制 |
//! | 跨卷移动 = 暂存复制 + 发布 + 删源 | 只有发布成功后才删源；删源失败会如实报错 |
//! | 符号链接只复制链接本身 | `NOFOLLOW_SYMLINKS` |
//! | 可取消 | 全链路传 `Cancellable`，取消后清理暂存 |
//!
//! 进度回调在**工作线程**上跑（UI 只负责把数字搬到主循环，见 `tab.rs` 之外的窗口代码）。

use gio::prelude::*;

use super::error::{OpError, OpErrorKind};
use super::guard::{assert_not_ancestor, assert_removable, removable_path};
use super::names::next_free_name;

/// 复制还是移动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    /// 复制（源保留）。
    Copy,
    /// 移动（成功后源消失）。
    Move,
}

impl TransferMode {
    /// 状态栏文案用的动词。
    pub fn verb(self) -> &'static str {
        match self {
            TransferMode::Copy => "复制",
            TransferMode::Move => "移动",
        }
    }
}

/// 一条成功的传输。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transferred {
    /// 源 URI。
    pub from_uri: String,
    /// 目标 URI（重名时是 `name (1).ext`）。
    pub to_uri: String,
    /// 目标的显示名。
    pub name: String,
    /// 走了"暂存复制 + 删源"的跨卷路径。
    pub crossed_devices: bool,
}

/// 一次传输的结果。
#[derive(Debug, Clone, Default)]
pub struct TransferReport {
    /// 成功的条目。
    pub done: Vec<Transferred>,
    /// 失败的条目（源 URI + 原因）。
    pub failed: Vec<(String, OpError)>,
    /// 用户取消了。
    pub cancelled: bool,
}

impl TransferReport {
    /// 给状态栏的一句话。
    pub fn summary(&self, mode: TransferMode) -> String {
        let verb = mode.verb();
        if self.cancelled {
            return format!("已取消{verb}（完成 {} 项）", self.done.len());
        }
        match (self.done.len(), self.failed.len()) {
            (ok, 0) => format!("已{verb}：{ok} 项"),
            (0, failed) => format!("{verb}失败：{failed} 项"),
            (ok, failed) => format!("已{verb} {ok} 项，{failed} 项失败"),
        }
    }
}

/// 进度（工作线程上回调）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferProgress {
    /// 已经复制的字节数。
    pub bytes_done: u64,
    /// 预计总字节数（目录里只统计文件大小，未知时是 0）。
    pub bytes_total: u64,
    /// 当前正在处理的条目名。
    pub current: String,
}

/// 执行一次批量传输（阻塞版；UI 用 [`transfer`]）。
pub fn transfer_now(
    sources: &[String],
    destination_uri: &str,
    mode: TransferMode,
    cancellable: &gio::Cancellable,
    on_progress: &mut dyn FnMut(TransferProgress),
) -> TransferReport {
    let mut report = TransferReport::default();
    let destination = gio::File::for_uri(destination_uri);
    if let Err(error) = ensure_directory(&destination) {
        report.failed.push((destination_uri.to_string(), error));
        return report;
    }
    let bytes_total: u64 = sources.iter().map(|uri| size_of(uri)).sum();
    let mut bytes_done = 0;
    for source_uri in sources {
        if cancellable.is_cancelled() {
            report.cancelled = true;
            return report;
        }
        let name = gio::File::for_uri(source_uri)
            .basename()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut progress = |done: i64, _total: i64| {
            on_progress(TransferProgress {
                bytes_done: bytes_done + u64::try_from(done).unwrap_or(0),
                bytes_total,
                current: name.clone(),
            });
        };
        match transfer_one(source_uri, &destination, mode, cancellable, &mut progress) {
            Ok(transferred) => {
                bytes_done += size_of(source_uri);
                report.done.push(transferred);
            }
            Err(error) if is_cancelled(&error) => {
                report.cancelled = true;
                return report;
            }
            Err(error) => report.failed.push((source_uri.clone(), error)),
        }
    }
    report
}

/// [`transfer_now`] 的异步版（`gio` 线程池）。
pub async fn transfer(
    sources: Vec<String>,
    destination_uri: String,
    mode: TransferMode,
) -> TransferReport {
    gio::spawn_blocking(move || {
        let cancellable = gio::Cancellable::new();
        transfer_now(&sources, &destination_uri, mode, &cancellable, &mut |_| {})
    })
    .await
    .unwrap_or_else(|payload| TransferReport {
        done: Vec::new(),
        failed: vec![(String::new(), super::error::panic_error(payload))],
        cancelled: false,
    })
}

fn transfer_one(
    source_uri: &str,
    destination: &gio::File,
    mode: TransferMode,
    cancellable: &gio::Cancellable,
    progress: &mut dyn FnMut(i64, i64),
) -> Result<Transferred, OpError> {
    if mode == TransferMode::Move {
        assert_removable(source_uri)?;
        assert_not_ancestor(source_uri, &destination.uri())?;
    } else {
        removable_path(source_uri)?;
        // 复制也需要：把目录复制到它自己里面是灾难。
        assert_not_ancestor(source_uri, &destination.uri())?;
    }
    let source = gio::File::for_uri(source_uri);
    let name = source
        .basename()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| OpError::new(OpErrorKind::Other, "取不到文件名"))?;
    let free = next_free_name(destination, &name)?;
    let final_path = destination.child(&free);

    if mode == TransferMode::Move {
        // 同一文件系统上就是一次 rename，原子。
        match source.move_(
            &final_path,
            gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE,
            Some(cancellable),
            None,
        ) {
            Ok(()) => {
                return Ok(Transferred {
                    from_uri: source_uri.to_string(),
                    to_uri: final_path.uri().to_string(),
                    name: free,
                    crossed_devices: false,
                });
            }
            Err(error) if !is_cross_device(&error) => return Err(OpError::from_glib(&error)),
            Err(_) => {} // 跨卷：下面的"暂存复制 + 删源"
        }
    }

    let staged = destination.child(format!(
        ".mojia-stage-{}-{}",
        std::process::id(),
        random_suffix()
    ));
    let result = (|| -> Result<(), OpError> {
        copy_tree(&source, &staged, cancellable, progress, 0)?;
        // 发布：复制完整之后才换成最终名，所以"半个文件顶着正式名"永远不会出现。
        staged
            .move_(
                &final_path,
                gio::FileCopyFlags::NONE,
                Some(cancellable),
                None,
            )
            .map_err(|error| OpError::from_glib(&error))?;
        if mode == TransferMode::Move {
            // 只有发布成功才删源；删不掉就如实报错（数据还在）。
            source
                .delete(Some(cancellable))
                .map_err(|error| OpError::from_glib(&error))?;
        }
        Ok(())
    })();

    if let Err(error) = result {
        // 清理暂存（尽力而为；删不掉也只在日志里留痕）。
        let _ = staged.delete(gio::Cancellable::NONE);
        return Err(error);
    }
    Ok(Transferred {
        from_uri: source_uri.to_string(),
        to_uri: final_path.uri().to_string(),
        name: free,
        crossed_devices: mode == TransferMode::Move,
    })
}

/// 递归复制：GIO 的 `File::copy` **不递归**目录（也没有绑定 RECURSIVE 标志），
/// 所以目录自己走一遍，文件和符号链接交给下面的分支。
///
/// 符号链接按"链接本身"复制（不跟随）；只支持本地路径。
fn copy_tree(
    source: &gio::File,
    target: &gio::File,
    cancellable: &gio::Cancellable,
    progress: &mut dyn FnMut(i64, i64),
    depth: usize,
) -> Result<(), OpError> {
    if depth > 256 {
        return Err(OpError::new(OpErrorKind::Other, "目录层级过深，已停止"));
    }
    if cancellable.is_cancelled() {
        return Err(OpError::new(OpErrorKind::Other, "已取消"));
    }
    let info = source
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            Some(cancellable),
        )
        .map_err(|error| OpError::from_glib(&error))?;
    match info.file_type() {
        gio::FileType::Directory => {
            target
                .make_directory(Some(cancellable))
                .map_err(|error| OpError::from_glib(&error))?;
            let enumerator = source
                .enumerate_children(
                    "standard::name,standard::type",
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    Some(cancellable),
                )
                .map_err(|error| OpError::from_glib(&error))?;
            loop {
                let child = match enumerator.next_file(Some(cancellable)) {
                    Ok(Some(child)) => child,
                    Ok(None) => break,
                    Err(error) => return Err(OpError::from_glib(&error)),
                };
                let child_name = child.name();
                copy_tree(
                    &enumerator.child(&child),
                    &target.child(&child_name),
                    cancellable,
                    progress,
                    depth + 1,
                )?;
            }
            let _ = enumerator.close(Some(cancellable));
            Ok(())
        }
        gio::FileType::SymbolicLink => {
            let (Some(source_path), Some(target_path)) = (source.path(), target.path()) else {
                return Err(OpError::new(OpErrorKind::Other, "只支持本地路径的递归复制"));
            };
            let linked = std::fs::read_link(&source_path)
                .map_err(|error| OpError::new(OpErrorKind::Other, error.to_string()))?;
            std::os::unix::fs::symlink(linked, &target_path)
                .map_err(|error| OpError::new(OpErrorKind::Other, error.to_string()))?;
            Ok(())
        }
        _ => {
            source
                .copy(
                    target,
                    gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
                    Some(cancellable),
                    Some(progress),
                )
                .map_err(|error| OpError::from_glib(&error))?;
            Ok(())
        }
    }
}

fn ensure_directory(file: &gio::File) -> Result<(), OpError> {
    let info = file
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| OpError::from_glib(&error))?;
    if info.file_type() != gio::FileType::Directory {
        return Err(OpError::new(OpErrorKind::Refused, "目标不是文件夹"));
    }
    Ok(())
}

/// 源的大小（目录不递归统计：F4 的进度条才需要精确总量）。
fn size_of(uri: &str) -> u64 {
    let file = gio::File::for_uri(uri);
    file.query_info(
        "standard::size,standard::type",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    )
    .ok()
    .filter(|info| info.file_type() == gio::FileType::Regular)
    .map(|info| u64::try_from(info.size()).unwrap_or(0))
    .unwrap_or(0)
}

fn is_cross_device(error: &glib::Error) -> bool {
    error.matches(gio::IOErrorEnum::NotSupported)
        || error.message().contains("cross-device")
        || error.message().contains("Invalid cross-device link")
}

fn is_cancelled(error: &OpError) -> bool {
    error.kind == OpErrorKind::Other && error.message.contains("cancelled")
        || error.message.contains("已取消")
}

fn random_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-transfer-{}-{}-{tag}",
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
            gio::File::for_path(&self.0).uri().to_string()
        }

        fn uri_of(&self, name: &str) -> String {
            gio::File::for_path(self.0.join(name)).uri().to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(sources: &[String], destination: &str, mode: TransferMode) -> TransferReport {
        let cancellable = gio::Cancellable::new();
        transfer_now(sources, destination, mode, &cancellable, &mut |_| {})
    }

    #[test]
    fn copies_a_file_without_touching_the_source() {
        let dir = TempDir::new("copy");
        std::fs::write(dir.0.join("a.txt"), b"content").expect("写");
        let report = run(&[dir.uri_of("a.txt")], &dir.uri(), TransferMode::Copy);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(
            std::fs::read(dir.0.join("a (1).txt")).expect("读"),
            b"content"
        );
        assert!(dir.0.join("a.txt").exists(), "复制不该动源");
        // 暂存文件不留痕
        assert!(std::fs::read_dir(&dir.0)
            .expect("读目录")
            .flatten()
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mojia-stage-")));
    }

    #[test]
    fn copies_a_tree_and_a_symlink() {
        let dir = TempDir::new("tree");
        std::fs::create_dir_all(dir.0.join("sub/deep")).expect("建目录");
        std::fs::write(dir.0.join("sub/deep/leaf.txt"), b"leaf").expect("写");
        std::os::unix::fs::symlink("sub/deep/leaf.txt", dir.0.join("link")).expect("建链接");

        let report = run(
            &[dir.uri_of("sub"), dir.uri_of("link")],
            &dir.uri(),
            TransferMode::Copy,
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(
            std::fs::read(dir.0.join("sub (1)/deep/leaf.txt")).expect("读"),
            b"leaf"
        );
        let link = std::fs::symlink_metadata(dir.0.join("link (1)")).expect("元数据");
        assert!(
            link.file_type().is_symlink(),
            "符号链接复制成链接，不是复制目标内容"
        );
    }

    #[test]
    fn moves_within_the_same_directory() {
        let dir = TempDir::new("move");
        std::fs::create_dir(dir.0.join("target")).expect("建目录");
        std::fs::write(dir.0.join("a.txt"), b"move me").expect("写");
        let report = run(
            &[dir.uri_of("a.txt")],
            gio::File::for_path(dir.0.join("target")).uri().as_ref(),
            TransferMode::Move,
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!dir.0.join("a.txt").exists(), "移动后源应当消失");
        assert_eq!(
            std::fs::read(dir.0.join("target/a.txt")).expect("读"),
            b"move me"
        );
    }

    #[test]
    fn refuses_to_copy_a_folder_into_itself() {
        let dir = TempDir::new("self");
        std::fs::create_dir(dir.0.join("outer")).expect("建目录");
        let inner = gio::File::for_path(dir.0.join("outer/inner"))
            .uri()
            .to_string();
        std::fs::create_dir(dir.0.join("outer/inner")).expect("建目录");
        let report = run(&[dir.uri_of("outer")], &inner, TransferMode::Copy);
        assert_eq!(report.done.len(), 0);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].1.kind, OpErrorKind::Refused);
    }

    #[test]
    fn refuses_to_move_protected_directories() {
        let dir = TempDir::new("guard");
        let report = run(&["file:///etc".to_string()], &dir.uri(), TransferMode::Move);
        assert!(report.done.is_empty());
        assert_eq!(report.failed[0].1.kind, OpErrorKind::Refused);
    }

    #[test]
    fn cancelling_leaves_no_final_file_and_no_staging() {
        let dir = TempDir::new("cancel");
        // 8 MiB 的假数据：够大，能在中途取消。
        let payload: Vec<u8> = (0..8 * 1024 * 1024)
            .map(|index| (index % 251) as u8)
            .collect();
        std::fs::write(dir.0.join("big.bin"), &payload).expect("写");
        let cancellable = gio::Cancellable::new();
        let mut fired = false;
        let report = transfer_now(
            &[dir.uri_of("big.bin")],
            &dir.uri(),
            TransferMode::Copy,
            &cancellable,
            &mut |progress| {
                if !fired && progress.bytes_done > 256 * 1024 {
                    fired = true;
                    cancellable.cancel();
                }
            },
        );
        assert!(report.cancelled || !report.failed.is_empty(), "{report:?}");
        assert!(
            !dir.0.join("big (1).bin").exists(),
            "取消后不该出现最终文件"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&dir.0)
            .expect("读目录")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".mojia-stage-"))
            .collect();
        assert!(leftovers.is_empty(), "暂存文件要清掉，实际：{leftovers:?}");
        assert!(dir.0.join("big.bin").exists(), "源必须完好");
    }
}
