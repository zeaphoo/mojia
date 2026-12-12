//! 端到端：**只用客户端 API**，跑真实的 `vfsd` + `mojia-vfsd-local`。
//!
//! 这一层验的是公开形状：地址解析、挂载、流式枚举、句柄读写、变更事件、
//! 以及"drop 就取消"这条不变量。协议细节在前面三个 crate 里已经验过了。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use mojia_vfs::{collect, Client, ListingEvent, OpenMode, WaitError};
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
    assert!(!mounted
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

    // 回收站还没实现：能力里就是 false，调用明确回 NotSupported
    assert_eq!(
        mounted.trash(&[f.vp("dir/b.txt")]).unwrap_err().kind,
        ErrorKind::NotSupported
    );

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
    let err = f.client.resolve("sftp://nas/home").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotSupported);
    assert!(err.message.contains("sftp"), "{}", err.message);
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
