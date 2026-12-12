//! 本地后端的测试：**对真实文件系统**做，不 mock。
//!
//! 这个后端的价值全在"和内核的行为一致"，mock 掉 `stat`/`open`/`inotify`
//! 就只能测到自己写的假设。

use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mojia_vfs_backend::{Backend, Ctx, EventSink};
use mojia_vfs_proto::{
    AttrSet, EntryKind, ErrorKind, Event, FileId, FileInfo, MutateOp, OpenMode, Perms, Sink,
    Summary, VfsPath,
};

use super::LocalBackend;

/// 临时目录，drop 时删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "mojia-vfs-local-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// 绝对 OS 路径 → `VfsPath`（本地挂载根就是 `/`，两者同形）。
    fn vp(&self, rel: &str) -> VfsPath {
        // `rel` 为空时是目录本身；注意不能拼出尾斜杠（`VfsPath` 只收规范形）
        let p = if rel.is_empty() {
            self.0.clone()
        } else {
            self.0.join(rel)
        };
        VfsPath::new(p.to_str().unwrap()).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Collect {
    rows: Vec<FileInfo>,
    progress: Vec<mojia_vfs_proto::Progress>,
    done: Option<Summary>,
    failed: Option<mojia_vfs_proto::Error>,
}

impl Sink for Collect {
    fn rows(&mut self, rows: Vec<FileInfo>) {
        self.rows.extend(rows);
    }
    fn progress(&mut self, p: mojia_vfs_proto::Progress) {
        self.progress.push(p);
    }
    fn done(&mut self, s: Summary) {
        self.done = Some(s);
    }
    fn fail(&mut self, e: mojia_vfs_proto::Error) {
        self.failed = Some(e);
    }
}

fn names(rows: &[FileInfo]) -> Vec<&str> {
    let mut v: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    v.sort();
    v
}

#[tokio::test]
async fn query_reports_dev_ino_identity_and_metadata() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"hello").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();

    let info = b.query(&d.vp("a.txt"), AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(info.name, "a.txt");
    assert_eq!(info.kind, EntryKind::File);
    assert_eq!(info.size, Some(5));
    assert!(info.mtime.is_some());
    assert!(info.perms.contains(Perms::READ));

    // 同一个文件再查一次：id 必须一样（这就是"身份"的定义）
    let again = b.query(&d.vp("a.txt"), AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(info.id, again.id);

    // 另一个文件必须不同 id
    fs::write(d.path().join("b.txt"), b"x").unwrap();
    let other = b.query(&d.vp("b.txt"), AttrSet::BASIC, &cx).await.unwrap();
    assert_ne!(info.id, other.id);
}

#[tokio::test]
async fn rename_keeps_the_same_file_id() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"hi").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    let before = b.query(&d.vp("a.txt"), AttrSet::BASIC, &cx).await.unwrap();

    b.mutate(
        MutateOp::Rename {
            from: d.vp("a.txt"),
            to: d.vp("b.txt"),
        },
        &cx,
    )
    .await
    .unwrap();

    let after = b.query(&d.vp("b.txt"), AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(before.id, after.id, "改名不该换身份");
}

#[tokio::test]
async fn enumerate_reports_kinds_and_skips_non_utf8_names() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"a").unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    std::os::unix::fs::symlink("a.txt", d.path().join("link")).unwrap();
    // 非 UTF-8 文件名：V1 跳过（见模块文档）
    let bad = d
        .path()
        .join(std::ffi::OsStr::from_bytes_checked(b"bad-\xff"));
    fs::write(&bad, b"x").unwrap();

    let b = LocalBackend::new();
    let mut sink = Collect::default();
    b.enumerate(&d.vp(""), AttrSet::ALL, &mut sink, &Ctx::new())
        .await
        .unwrap();

    assert_eq!(names(&sink.rows), ["a.txt", "link", "sub"]);
    let sub = sink.rows.iter().find(|r| r.name == "sub").unwrap();
    assert_eq!(sub.kind, EntryKind::Dir);
    let link = sink.rows.iter().find(|r| r.name == "link").unwrap();
    assert_eq!(link.kind, EntryKind::Symlink);
    // 临时目录可写 → 条目可删可改名
    assert!(sub.perms.contains(Perms::DELETE));
    assert!(sink.failed.is_none());
    assert_eq!(sink.done.unwrap().entries, 3);
}

#[tokio::test]
async fn open_gives_a_working_fd_and_stat_handle_does_not_need_a_path() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"hello").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();

    let opening = b.open(&d.vp("a.txt"), OpenMode::READ, &cx).await.unwrap();
    assert!(opening
        .opened
        .rights
        .contains(mojia_vfs_proto::Rights::READ));

    // fd 真的能读（客户端拿到 fd 后就是这样用的）
    let f = std::fs::File::from(opening.fd);
    let mut s = String::new();
    use std::io::Read;
    let mut f = f;
    f.read_to_string(&mut s).unwrap();
    assert_eq!(s, "hello");

    // 句柄还在后端表里：stat_handle 只认编号
    let info = b
        .stat_handle(opening.opened.handle, AttrSet::BASIC, &cx)
        .await
        .unwrap();
    assert_eq!(info.size, Some(5));

    b.close(opening.opened.handle).await;
    // 关闭幂等
    b.close(opening.opened.handle).await;
    assert_eq!(
        b.stat_handle(opening.opened.handle, AttrSet::BASIC, &cx)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Io
    );
}

#[tokio::test]
async fn write_then_truncate_roundtrip() {
    let d = TempDir::new();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    let path = d.vp("new.txt");

    let opening = b
        .open(
            &path,
            OpenMode::WRITE | OpenMode::CREATE | OpenMode::TRUNCATE,
            &cx,
        )
        .await
        .unwrap();
    assert!(opening
        .opened
        .rights
        .contains(mojia_vfs_proto::Rights::WRITE));
    let mut f = std::fs::File::from(opening.fd);
    use std::io::Write;
    f.write_all(b"abc").unwrap();
    drop(f);

    let info = b.query(&path, AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(info.size, Some(3));

    // 再以 truncate 打开：内容清空
    let opening = b
        .open(&path, OpenMode::WRITE | OpenMode::TRUNCATE, &cx)
        .await
        .unwrap();
    drop(std::fs::File::from(opening.fd));
    assert_eq!(fs::metadata(d.path().join("new.txt")).unwrap().len(), 0);
}

#[tokio::test]
async fn mkdir_symlink_and_delete() {
    let d = TempDir::new();
    let b = LocalBackend::new();
    let cx = Ctx::new();

    b.mutate(
        MutateOp::Mkdir {
            path: d.vp("newdir"),
        },
        &cx,
    )
    .await
    .unwrap();
    assert!(d.path().join("newdir").is_dir());

    b.mutate(
        MutateOp::Symlink {
            target: "newdir".into(),
            path: d.vp("ln"),
        },
        &cx,
    )
    .await
    .unwrap();
    assert_eq!(
        fs::read_link(d.path().join("ln"))
            .unwrap()
            .to_str()
            .unwrap(),
        "newdir"
    );

    // 非空目录不许删（不是"递归删除"）
    fs::write(d.path().join("newdir/x"), b"1").unwrap();
    assert_eq!(
        b.mutate(
            MutateOp::Delete {
                path: d.vp("newdir")
            },
            &cx
        )
        .await
        .unwrap_err()
        .kind,
        ErrorKind::NotEmpty
    );

    b.mutate(
        MutateOp::Delete {
            path: d.vp("newdir/x"),
        },
        &cx,
    )
    .await
    .unwrap();
    b.mutate(
        MutateOp::Delete {
            path: d.vp("newdir"),
        },
        &cx,
    )
    .await
    .unwrap();
    assert!(!d.path().join("newdir").exists());
}

#[test]
fn trash_moves_the_file_into_the_recycle_bin() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    assert!(b.caps().write.contains(mojia_vfs_proto::WriteCaps::TRASH));

    // `trash` crate 按 freedesktop 规范找回收站：把 XDG_DATA_HOME 指到临时目录，
    // 免得测试往真实用户的回收站里塞东西。
    let _guard = ENV_LOCK.lock().unwrap();
    let data_home = d.path().join("xdg-data");
    fs::create_dir_all(&data_home).unwrap();
    let old = std::env::var_os("XDG_DATA_HOME");
    std::env::set_var("XDG_DATA_HOME", &data_home);

    // 用 block_on 而不是 `.await`：环境变量是进程级的，锁必须持有到调用结束
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let r = rt.block_on(b.mutate(
        MutateOp::Trash {
            paths: vec![d.vp("a.txt")],
        },
        &cx,
    ));

    match old {
        Some(v) => std::env::set_var("XDG_DATA_HOME", v),
        None => std::env::remove_var("XDG_DATA_HOME"),
    }
    r.expect("回收站该成功");
    assert!(!d.path().join("a.txt").exists(), "原文件该不在了");
    let files = data_home.join("Trash/files");
    assert!(files.is_dir(), "该建出 Trash/files");
    assert_eq!(fs::read_dir(&files).unwrap().count(), 1);
}

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn plan(
    items: Vec<(&TempDir, &str, &str)>,
    mode: mojia_vfs_proto::TransferMode,
    on_conflict: mojia_vfs_proto::ConflictPolicy,
) -> mojia_vfs_proto::TransferPlan {
    mojia_vfs_proto::TransferPlan {
        items: items
            .iter()
            .map(|(d, from, to)| mojia_vfs_proto::TransferItem {
                from: mojia_vfs_proto::Location::new(
                    mojia_vfs_proto::MountId::from_raw(1),
                    d.vp(from),
                ),
                to: mojia_vfs_proto::Location::new(mojia_vfs_proto::MountId::from_raw(1), d.vp(to)),
            })
            .collect(),
        mode,
        on_conflict,
    }
}

#[tokio::test]
async fn copy_file_and_directory_recursively() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"hello").unwrap();
    fs::create_dir(d.path().join("tree")).unwrap();
    fs::write(d.path().join("tree/one.txt"), b"1").unwrap();
    fs::create_dir(d.path().join("tree/sub")).unwrap();
    fs::write(d.path().join("tree/sub/two.txt"), b"22").unwrap();

    let b = LocalBackend::new();
    let cx = Ctx::new();
    let mut sink = Collect::default();
    let report = b
        .transfer(
            &plan(
                vec![(&d, "a.txt", "b.txt"), (&d, "tree", "tree-copy")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Skip,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();

    assert!(report.is_all_ok());
    assert_eq!(fs::read_to_string(d.path().join("b.txt")).unwrap(), "hello");
    assert_eq!(
        fs::read_to_string(d.path().join("tree-copy/sub/two.txt")).unwrap(),
        "22"
    );
    // 复制不删源
    assert!(d.path().join("a.txt").exists());
    // 逐条都有结果
    assert_eq!(report.items.len(), 2);
    // 进度：至少有一条带 current
    assert!(!sink.progress.is_empty());
}

#[tokio::test]
async fn copy_does_not_follow_symlinks() {
    let d = TempDir::new();
    fs::write(d.path().join("real.txt"), b"x").unwrap();
    std::os::unix::fs::symlink("real.txt", d.path().join("link")).unwrap();

    let b = LocalBackend::new();
    let mut sink = Collect::default();
    b.transfer(
        &plan(
            vec![(&d, "link", "link2")],
            mojia_vfs_proto::TransferMode::Copy,
            mojia_vfs_proto::ConflictPolicy::Skip,
        ),
        &mut sink,
        &Ctx::new(),
    )
    .await
    .unwrap();

    // 复制出来还是链接，不是文件
    let md = fs::symlink_metadata(d.path().join("link2")).unwrap();
    assert!(md.file_type().is_symlink());
    assert_eq!(
        fs::read_link(d.path().join("link2")).unwrap().to_str(),
        Some("real.txt")
    );
}

#[tokio::test]
async fn move_keeps_the_same_file_id() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"data").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    let before = b.query(&d.vp("a.txt"), AttrSet::BASIC, &cx).await.unwrap();

    let mut sink = Collect::default();
    let report = b
        .transfer(
            &plan(
                vec![(&d, "a.txt", "moved.txt")],
                mojia_vfs_proto::TransferMode::Move,
                mojia_vfs_proto::ConflictPolicy::Skip,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert!(report.is_all_ok());

    let after = b
        .query(&d.vp("moved.txt"), AttrSet::BASIC, &cx)
        .await
        .unwrap();
    assert_eq!(before.id, after.id, "移动不换身份");
    assert!(!d.path().join("a.txt").exists());
}

#[tokio::test]
async fn conflict_policies() {
    let d = TempDir::new();
    fs::write(d.path().join("src.txt"), b"new").unwrap();
    fs::write(d.path().join("dst.txt"), b"old").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();

    // Skip：什么都不做
    let mut sink = Collect::default();
    let r = b
        .transfer(
            &plan(
                vec![(&d, "src.txt", "dst.txt")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Skip,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert!(matches!(
        r.items[0],
        mojia_vfs_proto::TransferOutcome::Skipped
    ));
    assert_eq!(fs::read_to_string(d.path().join("dst.txt")).unwrap(), "old");

    // Rename：落成 dst (1).txt
    let mut sink = Collect::default();
    let r = b
        .transfer(
            &plan(
                vec![(&d, "src.txt", "dst.txt")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Rename,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    match &r.items[0] {
        mojia_vfs_proto::TransferOutcome::Done { to, .. } => {
            assert_eq!(to.path.name(), Some("dst (1).txt"))
        }
        other => panic!("期望 Done，得到 {other:?}"),
    }

    // Overwrite：内容被换掉，且不留临时文件
    let mut sink = Collect::default();
    let r = b
        .transfer(
            &plan(
                vec![(&d, "src.txt", "dst.txt")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Overwrite,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert!(r.is_all_ok());
    assert_eq!(fs::read_to_string(d.path().join("dst.txt")).unwrap(), "new");
    let leftovers: Vec<_> = fs::read_dir(d.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("mojia-tmp"))
        .collect();
    assert!(leftovers.is_empty(), "临时文件必须清干净");
}

#[tokio::test]
async fn ask_is_refused_and_cancel_is_reported_per_item() {
    let d = TempDir::new();
    fs::write(d.path().join("a"), b"1").unwrap();
    fs::write(d.path().join("b"), b"2").unwrap();
    let b = LocalBackend::new();

    // Ask 由客户端展开，后端不该收到
    let mut sink = Collect::default();
    let err = b
        .transfer(
            &plan(
                vec![(&d, "a", "a2")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Ask,
            ),
            &mut sink,
            &Ctx::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotSupported);

    // 一开始就取消：每一条都如实记成 Cancelled
    let cx = Ctx::new();
    cx.handle().cancel();
    let mut sink = Collect::default();
    let r = b
        .transfer(
            &plan(
                vec![(&d, "a", "a2"), (&d, "b", "b2")],
                mojia_vfs_proto::TransferMode::Copy,
                mojia_vfs_proto::ConflictPolicy::Skip,
            ),
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert_eq!(r.items.len(), 2);
    assert!(r.items.iter().all(|i| matches!(
        i,
        mojia_vfs_proto::TransferOutcome::Failed(e) if e.kind == ErrorKind::Cancelled
    )));
    assert!(!d.path().join("a2").exists());
}

#[tokio::test]
async fn missing_paths_map_to_not_found() {
    let d = TempDir::new();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    assert_eq!(
        b.query(&d.vp("nope"), AttrSet::BASIC, &cx)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        b.open(&d.vp("nope"), OpenMode::READ, &cx)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

/// 事件收集器：把 `EventSink` 的调用转成 channel，测试里可以等它。
#[derive(Clone)]
struct Chan(Arc<Mutex<std::sync::mpsc::Sender<Event>>>);

impl EventSink for Chan {
    fn send(&self, event: Event) {
        let _ = self.0.lock().unwrap().send(event);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_reports_created_with_a_file_id() {
    let d = TempDir::new();
    let b = LocalBackend::new();
    let (tx, rx) = std::sync::mpsc::channel();
    b.watch(
        &d.vp(""),
        false,
        Arc::new(Chan(Arc::new(Mutex::new(tx)))),
        &Ctx::new(),
    )
    .await
    .unwrap();

    // 先建一个文件，再等事件（inotify 注册是同步的，所以不会漏）
    fs::write(d.path().join("new.txt"), b"x").unwrap();

    let event = tokio::task::spawn_blocking(move || {
        // 会先收到"创建"或"修改"，都算看到了这个文件
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::Created { id, path }) => return Some((id, path)),
                Ok(Event::Changed { id, path }) => return Some((id, path)),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    })
    .await
    .unwrap()
    .expect("5 秒内该收到事件");

    assert_eq!(event.1.name(), Some("new.txt"));
    // 事件带的 id 必须和 query 给的一致（"同源"是 C5 的不变量 ①）
    let info = b
        .query(&d.vp("new.txt"), AttrSet::BASIC, &Ctx::new())
        .await
        .unwrap();
    assert_eq!(event.0, info.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_reports_deleted_using_the_remembered_id() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();
    // 先枚举一次，让后端记住这个路径的身份
    let mut sink = Collect::default();
    b.enumerate(&d.vp(""), AttrSet::BASIC, &mut sink, &cx)
        .await
        .unwrap();
    let known: FileId = sink
        .rows
        .iter()
        .find(|r| r.name == "a.txt")
        .unwrap()
        .id
        .clone();

    let (tx, rx) = std::sync::mpsc::channel();
    b.watch(
        &d.vp(""),
        false,
        Arc::new(Chan(Arc::new(Mutex::new(tx)))),
        &cx,
    )
    .await
    .unwrap();

    fs::remove_file(d.path().join("a.txt")).unwrap();
    let got = tokio::task::spawn_blocking(move || loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Deleted { id, .. }) => return Some(id),
            Ok(_) => continue,
            Err(_) => return None,
        }
    })
    .await
    .unwrap();
    assert_eq!(got, Some(known), "删除事件必须复用枚举给的身份");
}

#[tokio::test]
async fn caps_match_what_is_implemented() {
    let b = LocalBackend::new();
    let caps = b.caps();
    assert!(caps
        .write
        .contains(mojia_vfs_proto::WriteCaps::ATOMIC_RENAME));
    assert!(caps.write.contains(mojia_vfs_proto::WriteCaps::SYMLINK));
    assert!(caps.write.contains(mojia_vfs_proto::WriteCaps::TRASH));
    assert!(caps.transfer.server_side_move);
    assert!(!caps.transfer.server_side_copy);
    assert!(caps.seek.can_seek());
    assert!(caps.watch.is_supported());
    assert_eq!(caps.limits.name_len_known(), Some(255));
    // 只读挂载的判定不在这里（vfsd 决定），本地后端自己什么都允许写
    assert_eq!(b.spec().backend, mojia_vfs_proto::BackendId::Local);
}

/// `VfsPath` 与 OS 路径同形，所以"地址就是路径"这件事在本地是最直接的。
#[test]
fn vfs_path_and_os_path_agree() {
    let d = TempDir::new();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let p = d.vp("a.txt");
    assert_eq!(std::path::Path::new(p.as_str()), d.path().join("a.txt"));
}

trait OsStrExtBytes {
    fn from_bytes_checked(b: &[u8]) -> &std::ffi::OsStr;
}

impl OsStrExtBytes for std::ffi::OsStr {
    fn from_bytes_checked(b: &[u8]) -> &std::ffi::OsStr {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b)
    }
}

#[allow(dead_code)]
fn assert_fd_valid(fd: &std::os::fd::OwnedFd) {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::fstat(fd.as_raw_fd(), &mut st) }, 0);
}
