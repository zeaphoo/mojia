//! 端到端：**只用客户端 API**，跑真实的 `vfsd` + `mojia-vfsd-local`。
//!
//! 这一层验的是公开形状：地址解析、挂载、流式枚举、句柄读写、变更事件、
//! 以及"drop 就取消"这条不变量。协议细节在前面三个 crate 里已经验过了。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use mojia_vfs::{
    collect, Client, ConflictPolicy, ListingEvent, Location, MountId, OpenMode, TransferEvent,
    TransferItem, TransferMode, TransferOutcome, TransferPlan, WaitError,
};
use mojia_vfs_proto::{AttrSet, EntryKind, ErrorKind, Event, VfsPath};

/// 集成测试拿不到别的 crate 的 `CARGO_BIN_EXE_*`，所以自己编一次。
fn ensure_binaries() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let st = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "mojia-vfsd", "-p", "mojia-vfsd-local"])
            .status()
            .expect("跑不了 cargo build");
        assert!(st.success(), "编不出 vfsd / worker");
    });
}

struct Fixture {
    dir: PathBuf,
    client: Client,
}

impl Fixture {
    fn new() -> Self {
        ensure_binaries();
        static N: AtomicU32 = AtomicU32::new(0);
        let uniq = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mojia-vfs-client-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let client = Client::with_socket_dir(dir.join("run")).expect("建不了客户端");
        Self { dir, client }
    }

    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn vp(&self, rel: &str) -> VfsPath {
        let p = if rel.is_empty() {
            self.data()
        } else {
            self.data().join(rel)
        };
        VfsPath::new(p.to_str().unwrap()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 客户端是"按需拉起 vfsd"，所以测试要自己负责收尸
        kill_daemon(&self.dir.join("run"));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn kill_daemon(dir: &Path) {
    let needle = dir.to_string_lossy().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(cmd) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmd = String::from_utf8_lossy(&cmd);
        if cmd.contains("mojia-vfsd") && cmd.contains(&needle) {
            if let Ok(pid) = name.parse::<i32>() {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[test]
fn resolve_mounts_and_reports_caps_before_any_listing() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();

    let (mounted, path) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    assert_eq!(path, f.vp(""));
    // 能力在枚举之前就到手（docs/25 §5.4）
    assert!(mounted.caps().seek.can_seek());
    assert!(mounted.caps().watch.is_supported());
    assert!(mounted
        .caps()
        .write
        .contains(mojia_vfs_proto::WriteCaps::TRASH));

    // 同一个 spec 再解析：复用同一个挂载
    let (again, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    assert_eq!(again.id(), mounted.id());
}

#[test]
fn listing_streams_rows_and_end() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("a.txt"), b"x").unwrap();
    std::fs::create_dir(f.data().join("sub")).unwrap();

    let (mounted, path) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    let mut listing = mounted.listing(&path, AttrSet::BASIC).unwrap();
    let rows = collect(&mut listing).unwrap();

    let mut names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["a.txt", "sub"]);
    assert!(listing.is_finished());

    // 身份稳定：query 拿到的 id 与枚举给的一致
    let info = mounted.query(&f.vp("a.txt"), AttrSet::BASIC).unwrap();
    let row = rows.iter().find(|r| r.name == "a.txt").unwrap();
    assert_eq!(row.id, info.id);
    assert_eq!(info.kind, EntryKind::File);
    assert_eq!(info.size, Some(1));
}

#[test]
fn open_gives_a_real_fd_and_close_is_sent_on_drop() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("a.txt"), b"hello vfs").unwrap();

    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    let mut file = mounted.open(&f.vp("a.txt"), OpenMode::READ).unwrap();
    assert!(file.rights().contains(mojia_vfs_proto::Rights::READ));
    let mut s = String::new();
    file.read_to_string(&mut s).unwrap();
    assert_eq!(s, "hello vfs");
    drop(file);

    // 写：create + truncate，再从文件系统确认（这条路径经过 worker 的 open）
    let mut out = mounted
        .open(
            &f.vp("new.txt"),
            OpenMode::WRITE | OpenMode::CREATE | OpenMode::TRUNCATE,
        )
        .unwrap();
    out.write_all(b"written through the vfs").unwrap();
    drop(out);
    assert_eq!(
        std::fs::read_to_string(f.data().join("new.txt")).unwrap(),
        "written through the vfs"
    );

    // 打开不存在的东西：闭集错误
    assert_eq!(
        mounted
            .open(&f.vp("nope"), OpenMode::READ)
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[test]
fn mutate_roundtrip() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    mounted.mkdir(&f.vp("dir")).unwrap();
    assert!(f.data().join("dir").is_dir());

    std::fs::write(f.data().join("dir/a.txt"), b"1").unwrap();
    mounted
        .rename(&f.vp("dir/a.txt"), &f.vp("dir/b.txt"))
        .unwrap();
    assert!(f.data().join("dir/b.txt").exists());

    mounted.symlink("b.txt", &f.vp("dir/link")).unwrap();
    assert_eq!(
        std::fs::read_link(f.data().join("dir/link"))
            .unwrap()
            .to_str(),
        Some("b.txt")
    );

    // 回收站本身在 backend 的测试里验（那里把 XDG_DATA_HOME 指到临时目录，
    // 免得往真实用户的回收站里塞东西）；这里只确认能力位对得上
    assert!(mounted
        .caps()
        .write
        .contains(mojia_vfs_proto::WriteCaps::TRASH));

    mounted.delete(&f.vp("dir/b.txt")).unwrap();
    mounted.delete(&f.vp("dir/link")).unwrap();
    mounted.delete(&f.vp("dir")).unwrap();
    assert!(!f.data().join("dir").exists());
}

#[test]
fn watch_delivers_events_with_ids() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    let mut watch = mounted.watch(&f.vp(""), false).unwrap();
    std::fs::write(f.data().join("fresh.txt"), b"x").unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut seen = None;
    while std::time::Instant::now() < deadline {
        match watch.recv_timeout(Duration::from_millis(500)) {
            Ok(Event::Created { id, path }) | Ok(Event::Changed { id, path }) => {
                seen = Some((id, path));
                break;
            }
            Ok(_) => continue,
            Err(WaitError::Timeout) => continue,
            Err(WaitError::Closed) => panic!("watch 断了"),
        }
    }
    let (id, path) = seen.expect("5 秒内该收到事件");
    assert_eq!(path.name(), Some("fresh.txt"));

    // 事件里的 id 与 query 同源
    let info = mounted.query(&f.vp("fresh.txt"), AttrSet::BASIC).unwrap();
    assert_eq!(id, info.id);
}

#[test]
fn dropping_a_listing_mid_stream_does_not_hang_the_client() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    // 造一批文件，保证枚举不是"一秒就完"
    for i in 0..2000 {
        std::fs::write(f.data().join(format!("f{i:04}.txt")), b"").unwrap();
    }
    let (mounted, path) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    for _ in 0..20 {
        let mut listing = mounted.listing(&path, AttrSet::BASIC).unwrap();
        // 收一批就走（模拟用户狂按方向键）
        let _ = listing.recv_timeout(Duration::from_millis(200));
        drop(listing);
    }

    // 客户端还活着：还能正常 query
    let info = mounted.query(&f.vp("f0000.txt"), AttrSet::BASIC).unwrap();
    assert_eq!(info.size, Some(0));
}

#[test]
fn unknown_backend_reports_the_backend_name() {
    let f = Fixture::new();
    // `dav` 还没有 worker 可执行文件：报"起不了 worker mojia-vfsd-dav"，
    // 而不是"不认识这个后端"——`vfsd` 不认识任何后端细节（docs/25 §8.1）。
    let err = f.client.resolve("dav://nas/share").unwrap_err();
    assert!(
        err.message.contains("mojia-vfsd-dav") || err.message.contains("后端"),
        "{err:?}"
    );
}

#[test]
fn bad_address_is_not_guessed() {
    let f = Fixture::new();
    let err = f.client.resolve("nas/home").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Other);
    assert!(err.message.contains("地址解析失败"), "{}", err.message);
}

#[test]
fn mounts_snapshot_and_unmount() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    let entries = f.client.mounts().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, mounted.id());

    let id = f.client.unmount(mounted.spec(), true).expect("卸载该成功");
    assert_eq!(id, mounted.id());
    assert!(f.client.mounts().unwrap().is_empty());
}

/// `ListingEvent` 在公开 API 里，别让 `dead_code` 之类的重构把它悄悄删掉。
#[test]
fn listing_events_are_public() {
    fn takes(_: ListingEvent) {}
    let _ = takes;
}

#[test]
fn transfer_copies_and_moves_through_the_client() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("a.txt"), b"payload").unwrap();
    std::fs::create_dir(f.data().join("dir")).unwrap();
    std::fs::write(f.data().join("dir/inner.txt"), b"inner").unwrap();

    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    let loc = |rel: &str| Location::new(mounted.id(), f.vp(rel));

    let plan = TransferPlan {
        items: vec![
            TransferItem {
                from: loc("a.txt"),
                to: loc("copy.txt"),
            },
            TransferItem {
                from: loc("dir"),
                to: loc("dir-copy"),
            },
        ],
        mode: TransferMode::Copy,
        on_conflict: ConflictPolicy::Skip,
    };
    let mut transfer = mounted.transfer(plan).unwrap();
    // 进度是契约：至少能收到一条，然后才是 Done
    let mut saw_progress = false;
    loop {
        match transfer.recv_timeout(Duration::from_secs(5)) {
            Ok(TransferEvent::Progress(_)) => saw_progress = true,
            Ok(TransferEvent::Done(report)) => {
                assert!(report.is_all_ok());
                assert_eq!(report.items.len(), 2);
                break;
            }
            Ok(TransferEvent::Failed(e)) => panic!("传输失败：{e}"),
            Err(WaitError::Timeout) => panic!("5 秒还没结束"),
            Err(WaitError::Closed) => panic!("连接断了"),
        }
    }
    assert!(saw_progress, "长操作必须有进度（docs/25 §3 C6 规则 5）");
    assert_eq!(
        std::fs::read_to_string(f.data().join("copy.txt")).unwrap(),
        "payload"
    );
    assert_eq!(
        std::fs::read_to_string(f.data().join("dir-copy/inner.txt")).unwrap(),
        "inner"
    );

    // 移动：源消失，身份不变
    let before = mounted.query(&f.vp("copy.txt"), AttrSet::BASIC).unwrap();
    let plan = TransferPlan {
        items: vec![TransferItem {
            from: loc("copy.txt"),
            to: loc("moved.txt"),
        }],
        mode: TransferMode::Move,
        on_conflict: ConflictPolicy::Skip,
    };
    let report = mounted.transfer(plan).unwrap().finish().unwrap();
    assert!(matches!(report.items[0], TransferOutcome::Done { .. }));
    assert!(!f.data().join("copy.txt").exists());
    let after = mounted.query(&f.vp("moved.txt"), AttrSet::BASIC).unwrap();
    assert_eq!(before.id, after.id, "移动不换身份");
}

#[test]
fn transfer_conflict_rename_lands_on_a_free_name() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("src.txt"), b"new").unwrap();
    std::fs::write(f.data().join("dst.txt"), b"old").unwrap();
    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    let plan = TransferPlan {
        items: vec![TransferItem {
            from: Location::new(mounted.id(), f.vp("src.txt")),
            to: Location::new(mounted.id(), f.vp("dst.txt")),
        }],
        mode: TransferMode::Copy,
        on_conflict: ConflictPolicy::Rename,
    };
    let report = mounted.transfer(plan).unwrap().finish().unwrap();
    match &report.items[0] {
        TransferOutcome::Done { to, .. } => assert_eq!(to.path.name(), Some("dst (1).txt")),
        other => panic!("期望 Done，得到 {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(f.data().join("dst.txt")).unwrap(),
        "old"
    );
}

#[test]
fn transfer_ask_is_refused_with_a_clear_reason() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("a"), b"1").unwrap();
    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();

    let plan = TransferPlan {
        items: vec![TransferItem {
            from: Location::new(mounted.id(), f.vp("a")),
            to: Location::new(mounted.id(), f.vp("b")),
        }],
        mode: TransferMode::Copy,
        on_conflict: ConflictPolicy::Ask,
    };
    let err = mounted.transfer(plan).unwrap().finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotSupported);
    assert!(err.message.contains("Ask"), "{}", err.message);
}

/// `Location`/`MountId` 在公开 API 里，别被重构悄悄删掉。
#[test]
fn location_types_are_public() {
    fn takes(_: Location, _: MountId) {}
    let _ = takes;
}

#[test]
fn materialize_hands_over_a_local_path_and_refuses_to_overwrite_silently() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.data()).unwrap();
    std::fs::write(f.data().join("a.txt"), b"v1").unwrap();
    let staging = f.dir.join("staging");

    let (mounted, path) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    let item = mounted
        .materialize(&path.join("a.txt").unwrap(), &staging)
        .expect("materialize 失败");

    // ① 交付的是本地路径，内容是远端那份
    assert!(item.local_path().starts_with(&staging));
    assert_eq!(std::fs::read(item.local_path()).unwrap(), b"v1");
    assert!(!item.is_pending(), "刚落下来不该算待上传");

    // ② 本地没改 → 上传是空操作（不制造无意义的写入）
    assert!(matches!(
        mounted
            .writeback(&item, mojia_vfs::WritebackPolicy::KeepCopy)
            .unwrap(),
        mojia_vfs::Writeback::Unchanged
    ));

    // ③ 本地改了 + 远端没动 → 传上去
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(item.local_path(), b"v2").unwrap();
    assert!(item.is_pending());
    match mounted
        .writeback(&item, mojia_vfs::WritebackPolicy::KeepCopy)
        .unwrap()
    {
        mojia_vfs::Writeback::Uploaded { bytes } => assert_eq!(bytes, 2),
        other => panic!("期望 Uploaded，得到 {other:?}"),
    }
    assert_eq!(std::fs::read(f.data().join("a.txt")).unwrap(), b"v2");
    // 上传走"临时名 → 改名"，临时文件不能留在远端目录里
    let leftovers: Vec<_> = std::fs::read_dir(f.data())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("mojia-part"))
        .collect();
    assert!(leftovers.is_empty(), "临时文件没清干净");

    // ④ 两边都改了 → **绝不默默覆盖**，落成冲突副本
    let item = mounted
        .materialize(&path.join("a.txt").unwrap(), &staging)
        .expect("再落一次");
    std::fs::write(f.data().join("a.txt"), b"colleague").unwrap(); // 远端变了
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(item.local_path(), b"mine").unwrap(); // 我也改了
    match mounted
        .writeback(&item, mojia_vfs::WritebackPolicy::KeepCopy)
        .unwrap()
    {
        mojia_vfs::Writeback::KeptCopy { copy, .. } => {
            assert_eq!(copy.name(), Some("a (冲突副本).txt"))
        }
        other => panic!("期望 KeptCopy，得到 {other:?}"),
    }
    assert_eq!(std::fs::read(f.data().join("a.txt")).unwrap(), b"colleague");
    assert_eq!(
        std::fs::read(f.data().join("a (冲突副本).txt")).unwrap(),
        b"mine"
    );

    // ⑤ 明确说了覆盖就覆盖
    let item = mounted
        .materialize(&path.join("a.txt").unwrap(), &staging)
        .expect("第三次落下来");
    std::fs::write(f.data().join("a.txt"), b"someone else").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(item.local_path(), b"forced").unwrap();
    assert!(matches!(
        mounted
            .writeback(&item, mojia_vfs::WritebackPolicy::Overwrite)
            .unwrap(),
        mojia_vfs::Writeback::Uploaded { .. }
    ));
    assert_eq!(std::fs::read(f.data().join("a.txt")).unwrap(), b"forced");
}

/// `docs/25` V3 ②：1000 个条目的复制要**逐条**报告，且取消是"停了就是停了"——
/// 不谎报、不把已经做完的抹掉。
#[test]
fn thousand_item_transfer_reports_every_item_and_cancels_honestly() {
    let f = Fixture::new();
    let src = f.data().join("src");
    let dst = f.data().join("dst");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    for i in 0..1000 {
        std::fs::write(src.join(format!("f{i:04}.txt")), format!("body {i}")).unwrap();
    }

    let (mounted, _) = f.client.resolve(f.data().to_str().unwrap()).unwrap();
    let src_vp = f.vp("src");
    let dst_vp = f.vp("dst");

    let plan = |names: &[String]| TransferPlan {
        items: names
            .iter()
            .map(|name| TransferItem {
                from: Location::new(mounted.id(), src_vp.join(name).unwrap()),
                to: Location::new(mounted.id(), dst_vp.join(name).unwrap()),
            })
            .collect(),
        mode: TransferMode::Copy,
        on_conflict: ConflictPolicy::Skip,
    };
    let names: Vec<String> = (0..1000).map(|i| format!("f{i:04}.txt")).collect();

    // ① 全量：每一条都有结果，没有折叠、没有遗漏
    let report = mounted.transfer(plan(&names)).unwrap().finish().unwrap();
    assert_eq!(report.items.len(), 1000, "逐条报告不能漏");
    assert!(report.is_all_ok(), "{:?}", report.items.iter().find(|i| !matches!(i, TransferOutcome::Done { .. })));
    assert_eq!(std::fs::read_dir(&dst).unwrap().count(), 1000);

    // ② 取消：停在哪算哪，**做完的那部分如实算 Done**，没做的算失败/取消
    let dst2 = f.data().join("dst2");
    std::fs::create_dir_all(&dst2).unwrap();
    let dst2_vp = f.vp("dst2");
    let names2: Vec<String> = (0..1000).map(|i| format!("c{i:04}.txt")).collect();
    for name in &names2 {
        std::fs::write(src.join(name), b"x").unwrap();
    }
    let mut transfer = mounted
        .transfer(TransferPlan {
            items: names2
                .iter()
                .map(|name| TransferItem {
                    from: Location::new(mounted.id(), src_vp.join(name).unwrap()),
                    to: Location::new(mounted.id(), dst2_vp.join(name).unwrap()),
                })
                .collect(),
            mode: TransferMode::Copy,
            on_conflict: ConflictPolicy::Skip,
        })
        .unwrap();
    // 取消是**尽力而为**：本地 1000 个小文件可能在取消帧被处理之前就做完了
    // （后端级的取消语义由 `mojia-vfsd-local` 的单测钉住）。这里验的是更重要的
    // 那条：不管拦下来多少，**报告必须与磁盘一致**——"说做了"就得真做了。
    transfer.request_cancel();
    let report = transfer.finish().unwrap();
    assert_eq!(report.items.len(), 1000, "取消之后也要逐条如实");
    let done = report
        .items
        .iter()
        .filter(|item| matches!(item, TransferOutcome::Done { .. }))
        .count();
    assert_eq!(
        std::fs::read_dir(&dst2).unwrap().count(),
        done,
        "报告的 Done 数量必须与目标目录里的文件数一致"
    );
}
