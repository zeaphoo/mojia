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

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mojia_vfs::{
    ConflictPolicy as VfsConflict, TransferEvent as VfsEvent, TransferMode as VfsMode,
};

use super::error::{OpError, OpErrorKind};
use super::guard::{assert_not_ancestor, assert_removable, removable_path};
use super::names::next_free_name;
use crate::fs;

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

    fn to_vfs(self) -> VfsMode {
        match self {
            TransferMode::Copy => VfsMode::Copy,
            TransferMode::Move => VfsMode::Move,
        }
    }
}

/// 冲突（目标已存在同名）时的策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictPolicy {
    /// 自动改名 `name (1).ext`（默认，最安全）。
    #[default]
    Rename,
    /// 跳过这一项。
    Skip,
    /// 替换已有项（**会先删除**目标，用户必须在对话框里明确选过）。
    Replace,
}

/// 一个待处理的冲突（传输前的预扫描结果）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// 源 URI。
    pub source_uri: String,
    /// 源的显示名。
    pub name: String,
    /// 目标处已存在的 URI。
    pub existing_uri: String,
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
    /// 跨了挂载（等价于旧的"跨设备"）。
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
    /// 按"跳过"被跳过的条目（源 URI + 名字）。
    pub skipped: Vec<(String, String)>,
}

impl TransferReport {
    /// 给状态栏的一句话。
    pub fn summary(&self, mode: TransferMode) -> String {
        let verb = mode.verb();
        if self.cancelled {
            return format!("已取消{verb}（完成 {} 项）", self.done.len());
        }
        let skipped = if self.skipped.is_empty() {
            String::new()
        } else {
            format!("，跳过 {} 项", self.skipped.len())
        };
        match (self.done.len(), self.failed.len()) {
            (ok, 0) => format!("已{verb}：{ok} 项{skipped}"),
            (0, failed) => format!("{verb}失败：{failed} 项{skipped}"),
            (ok, failed) => format!("已{verb} {ok} 项，{failed} 项失败{skipped}"),
        }
    }
}

/// 进度（工作线程上回调）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferProgress {
    /// 已经处理的字节数。
    pub bytes_done: u64,
    /// 预计总字节数（目录里只统计文件大小，未知时是 0）。
    pub bytes_total: u64,
    /// 当前正在处理的条目名。
    pub current: String,
}

/// URI 的最后一段（百分号已还原）。
fn basename(uri: &str) -> Option<String> {
    let trimmed = uri.trim_end_matches('/');
    let tail = trimmed.rsplit('/').next()?;
    if tail.is_empty() || tail.contains("://") {
        return None;
    }
    Some(
        glib::uri_unescape_string(tail, None::<&str>)
            .map(|value| value.to_string())
            .unwrap_or_else(|| tail.to_string()),
    )
}

/// 传输前扫一遍冲突（只看名字，不碰内容）。UI 用它决定要不要弹"冲突怎么办"。
pub fn conflicts(sources: &[String], destination_uri: &str) -> Vec<Conflict> {
    let mut found = Vec::new();
    for source_uri in sources {
        let Some(name) = basename(source_uri) else {
            continue;
        };
        let Ok(existing_uri) = fs::join(destination_uri, &name) else {
            continue;
        };
        if fs::exists_strict(&existing_uri).unwrap_or(false) {
            found.push(Conflict {
                source_uri: source_uri.clone(),
                name,
                existing_uri,
            });
        }
    }
    found
}

/// 执行一次批量传输（阻塞版；UI 用 [`TransferTask`]）。
///
/// 暂存/发布/跨卷这些细节现在在 worker 里（`docs/25` §3 C4）：客户端只说
/// "把这些搬到那里、冲突怎么办、进度给我"，不再自己实现一遍原子写。
pub fn transfer_now(
    sources: &[String],
    destination_uri: &str,
    mode: TransferMode,
    policy: ConflictPolicy,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(TransferProgress),
) -> TransferReport {
    let mut report = TransferReport::default();
    let fs = match fs::shared() {
        Ok(fs) => fs,
        Err(error) => {
            report
                .failed
                .push((destination_uri.to_string(), OpError::from_entry(error)));
            return report;
        }
    };
    if !fs.is_dir(destination_uri) {
        report.failed.push((
            destination_uri.to_string(),
            OpError::new(OpErrorKind::Other, "目标不是文件夹"),
        ));
        return report;
    }

    let bytes_total: u64 = sources
        .iter()
        .map(|uri| fs.info(uri).ok().and_then(|info| info.size).unwrap_or(0))
        .sum();
    let mut bytes_done = 0u64;

    for source_uri in sources {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return report;
        }
        let Some(name) = basename(source_uri) else {
            report.failed.push((
                source_uri.clone(),
                OpError::new(OpErrorKind::Other, "取不到文件名"),
            ));
            continue;
        };

        // 守卫：移动要更严（源会消失）；复制也不能把目录放进它自己里面。
        let guard = if mode == TransferMode::Move {
            assert_removable(source_uri)
                .and_then(|_| assert_not_ancestor(source_uri, destination_uri))
        } else {
            removable_path(source_uri)
                .and_then(|_| assert_not_ancestor(source_uri, destination_uri))
        };
        if let Err(error) = guard {
            report.failed.push((source_uri.clone(), error));
            continue;
        }

        let taken = fs::join(destination_uri, &name)
            .ok()
            .and_then(|uri| fs::exists_strict(&uri).ok())
            .unwrap_or(false);
        let target_name = match (taken, policy) {
            (false, _) => name.clone(),
            (true, ConflictPolicy::Skip) => {
                report.skipped.push((source_uri.clone(), name.clone()));
                continue;
            }
            (true, ConflictPolicy::Rename) => match next_free_name(destination_uri, &name) {
                Ok(free) => free,
                Err(error) => {
                    report.failed.push((source_uri.clone(), error));
                    continue;
                }
            },
            (true, ConflictPolicy::Replace) => name.clone(),
        };
        let Ok(target_uri) = fs::join(destination_uri, &target_name) else {
            report.failed.push((
                source_uri.clone(),
                OpError::new(OpErrorKind::Other, "拼不出目标地址"),
            ));
            continue;
        };
        let conflict = if policy == ConflictPolicy::Replace {
            VfsConflict::Overwrite
        } else {
            VfsConflict::Skip
        };

        match transfer_one(
            source_uri,
            &target_uri,
            &target_name,
            mode,
            conflict,
            cancel,
            on_progress,
            &mut bytes_done,
            bytes_total,
        ) {
            Ok(transferred) => report.done.push(transferred),
            Err(error) if error.message.contains("已取消") => {
                report.cancelled = true;
                return report;
            }
            Err(error) => report.failed.push((source_uri.clone(), error)),
        }
    }
    report
}

/// [`transfer_now`] 的异步版。
pub async fn transfer(
    sources: Vec<String>,
    destination_uri: String,
    mode: TransferMode,
) -> TransferReport {
    super::run_blocking(move || {
        let cancel = Arc::new(AtomicBool::new(false));
        Ok(transfer_now(
            &sources,
            &destination_uri,
            mode,
            ConflictPolicy::Rename,
            &cancel,
            &mut |_| {},
        ))
    })
    .await
    .unwrap_or_else(|error| TransferReport {
        done: Vec::new(),
        failed: vec![(String::new(), error)],
        cancelled: false,
        skipped: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn transfer_one(
    source_uri: &str,
    target_uri: &str,
    target_name: &str,
    mode: TransferMode,
    conflict: VfsConflict,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(TransferProgress),
    bytes_done: &mut u64,
    bytes_total: u64,
) -> Result<Transferred, OpError> {
    let (from_mounted, from_path) = fs::shared()
        .and_then(|fs| fs.mounted(source_uri))
        .map_err(OpError::from_entry)?;
    let (to_mounted, to_path) = fs::shared()
        .and_then(|fs| fs.mounted(target_uri))
        .map_err(OpError::from_entry)?;
    let crossed = from_mounted.id() != to_mounted.id();

    let plan = mojia_vfs::TransferPlan {
        items: vec![mojia_vfs::TransferItem {
            from: mojia_vfs::Location::new(from_mounted.id(), from_path),
            to: mojia_vfs::Location::new(to_mounted.id(), to_path),
        }],
        mode: mode.to_vfs(),
        on_conflict: conflict,
    };
    let mut transfer = to_mounted
        .transfer(plan)
        .map_err(|error| OpError::from_entry(fs::map_error(error)))?;

    let mut asked = false;
    loop {
        if !asked && cancel.load(Ordering::Relaxed) {
            // 请求取消，但**继续收终态**：worker 可能刚好已经把这一项做完了，
            // 那就如实报成功——"取消了但其实文件已经在"不能谎报成取消。
            asked = true;
            transfer.request_cancel();
        }
        match transfer.recv_timeout(Duration::from_millis(200)) {
            Ok(VfsEvent::Progress(progress)) => {
                on_progress(TransferProgress {
                    bytes_done: *bytes_done + progress.done,
                    bytes_total,
                    current: target_name.to_string(),
                });
            }
            Ok(VfsEvent::Done(report)) => {
                return match report.items.into_iter().next() {
                    Some(mojia_vfs::TransferOutcome::Done { to, bytes }) => {
                        *bytes_done += bytes;
                        Ok(Transferred {
                            from_uri: source_uri.to_string(),
                            to_uri: fs::uri_of(to_mounted.spec(), &to.path),
                            name: target_name.to_string(),
                            crossed_devices: crossed,
                        })
                    }
                    Some(mojia_vfs::TransferOutcome::Skipped) => {
                        Err(OpError::new(OpErrorKind::AlreadyExists, "目标已存在"))
                    }
                    Some(mojia_vfs::TransferOutcome::Failed(error)) => {
                        Err(OpError::from_entry(fs::map_error(error)))
                    }
                    None => Err(OpError::new(OpErrorKind::Other, "传输没有结果")),
                };
            }
            Ok(VfsEvent::Failed(error)) => {
                return Err(OpError::from_entry(fs::map_error(error)));
            }
            Err(mojia_vfs::WaitError::Timeout) => continue,
            Err(mojia_vfs::WaitError::Closed) => {
                return Err(OpError::new(OpErrorKind::Other, "传输中途断开"));
            }
        }
    }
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
            glib::filename_to_uri(&self.0, None::<&str>)
                .unwrap()
                .to_string()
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

    fn run(sources: &[String], destination: &str, mode: TransferMode) -> TransferReport {
        let cancel = Arc::new(AtomicBool::new(false));
        transfer_now(
            sources,
            destination,
            mode,
            ConflictPolicy::Rename,
            &cancel,
            &mut |_| {},
        )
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
            glib::filename_to_uri(dir.0.join("target"), None::<&str>)
                .unwrap()
                .as_ref(),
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
    fn conflicts_are_found_before_touching_anything() {
        let dir = TempDir::new("conflicts");
        std::fs::write(dir.0.join("a.txt"), b"new").expect("写");
        std::fs::create_dir(dir.0.join("dest")).expect("建目录");
        std::fs::write(dir.0.join("dest/a.txt"), b"old").expect("写");
        let destination = glib::filename_to_uri(dir.0.join("dest"), None::<&str>)
            .unwrap()
            .to_string();
        let found = conflicts(
            &[dir.uri_of("a.txt"), dir.uri_of("missing.txt")],
            &destination,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "a.txt");
        assert!(found[0].existing_uri.ends_with("/dest/a.txt"));
        // 预扫描不许动任何东西
        assert_eq!(std::fs::read(dir.0.join("dest/a.txt")).expect("读"), b"old");
    }

    #[test]
    fn skip_policy_leaves_both_sides_alone() {
        let dir = TempDir::new("skip");
        std::fs::write(dir.0.join("a.txt"), b"new").expect("写");
        std::fs::create_dir(dir.0.join("dest")).expect("建目录");
        std::fs::write(dir.0.join("dest/a.txt"), b"old").expect("写");
        let destination = glib::filename_to_uri(dir.0.join("dest"), None::<&str>)
            .unwrap()
            .to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let report = transfer_now(
            &[dir.uri_of("a.txt")],
            &destination,
            TransferMode::Copy,
            ConflictPolicy::Skip,
            &cancel,
            &mut |_| {},
        );
        assert!(report.done.is_empty());
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(std::fs::read(dir.0.join("dest/a.txt")).expect("读"), b"old");
        assert!(dir.0.join("a.txt").exists());
    }

    #[test]
    fn replace_policy_swaps_the_existing_item() {
        let dir = TempDir::new("replace");
        std::fs::write(dir.0.join("a.txt"), b"new").expect("写");
        std::fs::create_dir(dir.0.join("dest")).expect("建目录");
        std::fs::write(dir.0.join("dest/a.txt"), b"old").expect("写");
        let destination = glib::filename_to_uri(dir.0.join("dest"), None::<&str>)
            .unwrap()
            .to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let report = transfer_now(
            &[dir.uri_of("a.txt")],
            &destination,
            TransferMode::Copy,
            ConflictPolicy::Replace,
            &cancel,
            &mut |_| {},
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(std::fs::read(dir.0.join("dest/a.txt")).expect("读"), b"new");
        // 替换用的中间目录不许留下
        assert!(std::fs::read_dir(dir.0.join("dest"))
            .expect("读")
            .flatten()
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mojia-replaced-")));
    }

    #[test]
    fn task_stream_reports_progress_and_done() {
        let dir = TempDir::new("task");
        std::fs::write(dir.0.join("a.txt"), b"stream me").expect("写");
        let task = TransferTask::start(
            vec![dir.uri_of("a.txt")],
            dir.uri(),
            TransferMode::Copy,
            ConflictPolicy::Rename,
        );
        let mut saw_progress = false;
        let done = crate::entry::block_on(async {
            while let Some(event) = task.recv().await {
                match event {
                    TransferEvent::Progress(_) => saw_progress = true,
                    TransferEvent::Done(report) => return *report,
                }
            }
            panic!("通道提前关闭");
        });
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert_eq!(done.done.len(), 1);
        assert!(saw_progress, "应当至少报一次进度");
        assert!(dir.0.join("a (1).txt").exists());
    }

    #[test]
    fn token_can_cancel_a_running_task() {
        let dir = TempDir::new("token");
        let payload: Vec<u8> = (0..4 * 1024 * 1024)
            .map(|index| (index % 241) as u8)
            .collect();
        std::fs::write(dir.0.join("big.bin"), &payload).expect("写");
        let task = TransferTask::start(
            vec![dir.uri_of("big.bin")],
            dir.uri(),
            TransferMode::Copy,
            ConflictPolicy::Rename,
        );
        let token = task.token();
        let report = crate::entry::block_on(async {
            while let Some(event) = task.recv().await {
                match event {
                    TransferEvent::Progress(progress) if progress.bytes_done > 0 => token.cancel(),
                    TransferEvent::Progress(_) => {}
                    TransferEvent::Done(report) => return *report,
                }
            }
            panic!("通道提前关闭");
        });
        if report.cancelled {
            assert!(!dir.0.join("big (1).bin").exists(), "取消后不该有最终文件");
        }
        assert!(dir.0.join("big.bin").exists(), "源必须完好");
    }

    #[test]
    fn refuses_to_copy_a_folder_into_itself() {
        let dir = TempDir::new("self");
        std::fs::create_dir(dir.0.join("outer")).expect("建目录");
        let inner = glib::filename_to_uri(dir.0.join("outer/inner"), None::<&str>)
            .unwrap()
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
        // 取消是**协作式**的：已经开始的复制会在下一个块边界停下。
        // 这里在开始之前就取消——确定性地验"一个字节都不写、也不留暂存"，
        // 而不是去赌一次跨进程往返和 8 MiB 复制谁更快。
        let cancel = Arc::new(AtomicBool::new(false));
        cancel.store(true, Ordering::Relaxed);
        let report = transfer_now(
            &[dir.uri_of("big.bin")],
            &dir.uri(),
            TransferMode::Copy,
            ConflictPolicy::Rename,
            &cancel,
            &mut |_progress: TransferProgress| {},
        );
        assert!(report.cancelled, "{report:?}");
        assert!(
            !dir.0.join("big (1).bin").exists(),
            "取消后不该出现最终文件"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&dir.0)
            .expect("读目录")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".mojia-tmp-") || name.starts_with(".mojia-stage-"))
            .collect();
        assert!(leftovers.is_empty(), "暂存文件要清掉，实际：{leftovers:?}");
        assert!(dir.0.join("big.bin").exists(), "源必须完好");
    }
}

/// 一次传输的进度/结束事件（UI 用）。
#[derive(Debug, Clone)]
pub enum TransferEvent {
    /// 进度。
    Progress(TransferProgress),
    /// 结束（成功、部分失败或取消）。
    Done(Box<TransferReport>),
}

/// 取消句柄（协作式标志，UI 层不碰任何 I/O 类型）。
#[derive(Debug, Clone)]
pub struct TransferToken {
    cancel: Arc<AtomicBool>,
}

impl TransferToken {
    /// 造一个没被取消的句柄。
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 请求取消（工作线程在下一个检查点停下；worker 那边会把半成品清掉）。
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// 是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Default for TransferToken {
    fn default() -> Self {
        Self::new()
    }
}

/// 跑在 `gio` 线程池上的一次传输：事件从通道里来，主循环只负责消费。
///
/// 用法：
///
/// ```ignore
/// let task = TransferTask::start(sources, destination, mode, policy);
/// let token = task.token();
/// glib::spawn_future_local(async move {
///     while let Some(event) = task.recv().await { /* … */ }
/// });
/// ```
pub struct TransferTask {
    token: TransferToken,
    receiver: async_channel::Receiver<TransferEvent>,
}

impl TransferTask {
    /// 开始传输（立刻返回，工作在 `gio` 线程池上跑）。
    pub fn start(
        sources: Vec<String>,
        destination_uri: String,
        mode: TransferMode,
        policy: ConflictPolicy,
    ) -> Self {
        let token = TransferToken::new();
        let (sender, receiver) = async_channel::unbounded::<TransferEvent>();
        let cancel = token.cancel.clone();
        std::thread::Builder::new()
            .name("mojia-files-transfer".to_string())
            .spawn(move || {
                let progress_sender = sender.clone();
                let report = transfer_now(
                    &sources,
                    &destination_uri,
                    mode,
                    policy,
                    &cancel,
                    &mut |progress: TransferProgress| {
                        let _ = progress_sender.send_blocking(TransferEvent::Progress(progress));
                    },
                );
                let _ = sender.send_blocking(TransferEvent::Done(Box::new(report)));
            })
            .ok();
        Self { token, receiver }
    }

    /// 取消句柄。
    pub fn token(&self) -> TransferToken {
        self.token.clone()
    }

    /// 等下一条事件；通道关闭时返回 `None`。
    pub async fn recv(&self) -> Option<TransferEvent> {
        self.receiver.recv().await.ok()
    }
}
