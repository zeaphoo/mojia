//! 对着真的 `/dev/fuse` 跑一遍：挂上视图，用普通的 `std::fs` 读（就等于外部程序）。
//!
//! 没有 `/dev/fuse` 或沙箱不许挂载的环境**跳过**（不是失败）：这条测试验的是
//! 真内核行为，不是我们的逻辑。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use mojia_vfs::Client;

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

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        ensure_binaries();
        static N: AtomicU32 = AtomicU32::new(0);
        let uniq = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("mojia-vfs-fuse-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("mnt")).unwrap();
        Self { dir }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        kill_daemon(&self.dir.join("run"));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn fuse_view_projects_the_mount_table_and_is_read_only() {
    let f = Fixture::new();
    let data = f.dir.join("data");
    std::fs::write(data.join("a.txt"), b"hello from vfs").unwrap();
    std::fs::create_dir(data.join("sub")).unwrap();
    std::fs::write(data.join("sub/b.txt"), b"nested").unwrap();

    let client = Client::with_socket_dir(f.dir.join("run")).unwrap();
    let (mounted, _) = client.resolve(data.to_str().unwrap()).unwrap();
    let expected = mojia_vfs_fuse::view_name(mounted.spec());

    let mnt = f.dir.join("mnt");
    let view = mojia_vfs_fuse::View::new(client).mount(&mnt);
    let live = match view {
        Ok(live) => live,
        Err(error) => {
            // 沙箱里通常没有挂载权限：跳过，但把原因说清楚
            eprintln!("跳过：挂不上 FUSE（{error}），这个环境不给挂载权限");
            return;
        }
    };

    // ① 视图根 = 挂载表（`view/<spec>`）
    let rows: Vec<String> = std::fs::read_dir(live.mountpoint())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        rows.contains(&expected),
        "根目录里应该有 {expected}，实际 {rows:?}"
    );

    // ② `cat` 一个文件（外部程序看到的就是这个）
    // `local` 后端的根是文件系统根（VfsPath 就是绝对路径），所以从视图里
    // 定位到我们造的那个临时目录。
    let root = live.mountpoint().join(&expected);
    let inner = root.join(data.strip_prefix("/").unwrap());
    assert_eq!(
        std::fs::read_to_string(inner.join("a.txt")).unwrap(),
        "hello from vfs"
    );
    // ③ 子目录也能进去
    assert_eq!(
        std::fs::read_to_string(inner.join("sub/b.txt")).unwrap(),
        "nested"
    );
    let sub: Vec<String> = std::fs::read_dir(inner.join("sub"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(sub, ["b.txt"]);

    // ④ 只读：写要如实失败（EROFS），不是悄悄成功
    let error = std::fs::write(inner.join("a.txt"), b"nope").unwrap_err();
    assert_eq!(
        error.raw_os_error(),
        Some(libc::EROFS),
        "只读视图必须报 EROFS，实际 {error:?}"
    );
}
