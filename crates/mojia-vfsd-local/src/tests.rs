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
    done: Option<Summary>,
    failed: Option<mojia_vfs_proto::Error>,
}

impl Sink for Collect {
    fn rows(&mut self, rows: Vec<FileInfo>) {
        self.rows.extend(rows);
    }
    fn progress(&mut self, _p: mojia_vfs_proto::Progress) {}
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

#[tokio::test]
async fn trash_and_transfer_are_honestly_unsupported() {
    let d = TempDir::new();
    fs::write(d.path().join("a"), b"x").unwrap();
    let b = LocalBackend::new();
    let cx = Ctx::new();

    // 能力清单里没有 TRASH，就不能"看起来能删到回收站"
    assert!(!b.caps().write.contains(mojia_vfs_proto::WriteCaps::TRASH));
    assert_eq!(
        b.mutate(
            MutateOp::Trash {
                paths: vec![d.vp("a")]
            },
            &cx
        )
        .await
        .unwrap_err()
        .kind,
        ErrorKind::NotSupported
    );

    let mut sink = Collect::default();
    let plan = mojia_vfs_proto::TransferPlan {
        items: vec![],
        mode: mojia_vfs_proto::TransferMode::Copy,
        on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
    };
    assert_eq!(
        b.transfer(&plan, &mut sink, &cx).await.unwrap_err().kind,
        ErrorKind::NotSupported
    );
    assert!(!b.caps().transfer.server_side_copy);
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
    assert!(!caps.write.contains(mojia_vfs_proto::WriteCaps::TRASH));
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
