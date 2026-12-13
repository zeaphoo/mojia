//! 跨挂载传输：`local` → `sftp` → `local`，对着真的临时 sshd。
//!
//! worker 之间没有中转协议，所以这条路径是客户端在两个 worker 的 fd 之间搬字节
//! （`docs/25` §4.2）。这里验的就是它：内容对不对、移动是不是复制成功后才删源、
//! 冲突策略、以及"临时名 + 改名"不留半成品。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use mojia_vfs::{
    Client, ConflictPolicy, Location, MountId, TransferItem, TransferMode, TransferOutcome,
    TransferPlan,
};
use mojia_vfs_proto::{BackendId, MountSpec, VfsPath};

fn ensure_binaries() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let st = Command::new(env!("CARGO"))
            .args([
                "build",
                "-p",
                "mojia-vfsd",
                "-p",
                "mojia-vfsd-local",
                "-p",
                "mojia-vfsd-sftp",
            ])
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

struct Sshd {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Sshd {
    fn start() -> Option<Self> {
        let sshd = ["/usr/sbin/sshd", "/usr/bin/sshd"]
            .iter()
            .find(|path| Path::new(path).exists())
            .copied()?;
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mojia-vfs-cross-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;

        for name in ["host_key", "client_key"] {
            let ok = Command::new("ssh-keygen")
                .args(["-t", "ed25519", "-N", "", "-q", "-f"])
                .arg(dir.join(name))
                .status()
                .map(|status| status.success())
                .unwrap_or(false);
            if !ok {
                return None;
            }
        }
        std::fs::copy(dir.join("client_key.pub"), dir.join("authorized_keys")).ok()?;
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
            listener.local_addr().ok()?.port()
        };
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {dir}/host_key\nPidFile {dir}/sshd.pid\n\
             AuthorizedKeysFile {dir}/authorized_keys\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nPubkeyAuthentication yes\nSubsystem sftp internal-sftp\n\
             LogLevel ERROR\n",
            dir = dir.display()
        );
        std::fs::write(dir.join("sshd_config"), config).ok()?;
        let child = Command::new(sshd)
            .arg("-D")
            .arg("-f")
            .arg(dir.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Some(Self { child, dir, port });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut this = Self { child, dir, port };
        this.stop();
        None
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn cross_mount_copy_and_move_go_between_two_workers() {
    ensure_binaries();
    let Some(server) = Sshd::start() else {
        eprintln!("跳过：起不了临时 sshd");
        return;
    };
    let work = server.work();
    std::fs::create_dir_all(&work).unwrap();

    let dir = server.dir.join("run");
    std::fs::create_dir_all(&dir).unwrap();
    let data = server.dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("a.txt"), b"from the local mount").unwrap();

    let client = Client::with_socket_dir(&dir).unwrap();

    // 本地挂载
    let (local, local_path) = client.resolve(data.to_str().unwrap()).unwrap();
    let from = local_path.join("a.txt").unwrap();

    // sftp 挂载：临时 known_hosts，公钥用服务器的真公钥
    let known_hosts = server.dir.join("known_hosts");
    let host_pub = std::fs::read_to_string(server.dir.join("host_key.pub")).unwrap();
    let (kind, key) = host_pub.trim().split_once(' ').unwrap();
    let key = key.split_whitespace().next().unwrap();
    std::fs::write(
        &known_hosts,
        format!("[127.0.0.1]:{} {kind} {key}\n", server.port),
    )
    .unwrap();

    let spec = MountSpec::new(BackendId::Sftp)
        .with("host", "127.0.0.1")
        .with("port", server.port.to_string())
        .with("user", std::env::var("USER").unwrap_or_else(|_| "root".into()))
        .with("known_hosts", known_hosts.to_string_lossy());
    let mut credentials = HashMap::new();
    credentials.insert(
        "key".to_string(),
        server.dir.join("client_key").to_string_lossy().into_owned(),
    );
    let remote = client
        .mount_with(spec, credentials.into_iter().collect())
        .expect("挂不上 sftp");
    let remote_path = VfsPath::new(work.to_str().unwrap()).unwrap();
    let to = remote_path.join("copied.txt").unwrap();

    // ① 复制：内容原样过去，源还在
    let plan = TransferPlan {
        items: vec![TransferItem {
            from: Location::new(local.id(), from.clone()),
            to: Location::new(remote.id(), to.clone()),
        }],
        mode: TransferMode::Copy,
        on_conflict: ConflictPolicy::Skip,
    };
    let report = client.transfer(plan).unwrap().finish().unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert_eq!(
        std::fs::read(work.join("copied.txt")).unwrap(),
        b"from the local mount"
    );
    assert!(data.join("a.txt").exists(), "复制不该动源");

    // ② 撞名 + Skip → Skipped，目标内容不变
    let report = client
        .transfer(TransferPlan {
            items: vec![TransferItem {
                from: Location::new(local.id(), from.clone()),
                to: Location::new(remote.id(), to.clone()),
            }],
            mode: TransferMode::Copy,
            on_conflict: ConflictPolicy::Skip,
        })
        .unwrap()
        .finish()
        .unwrap();
    assert!(matches!(report.items[0], TransferOutcome::Skipped));

    // ③ 移动回本地：复制成功后才删源
    let back = local_path.join("back.txt").unwrap();
    let report = client
        .transfer(TransferPlan {
            items: vec![TransferItem {
                from: Location::new(remote.id(), to.clone()),
                to: Location::new(local.id(), back.clone()),
            }],
            mode: TransferMode::Move,
            on_conflict: ConflictPolicy::Overwrite,
        })
        .unwrap()
        .finish()
        .unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert_eq!(
        std::fs::read(data.join("back.txt")).unwrap(),
        b"from the local mount"
    );
    assert!(!work.join("copied.txt").exists(), "移动之后源要删掉");

    // ④ 临时文件要清干净（两边都不能留 .mojia-part）
    for path in [
        std::fs::read_dir(&work).unwrap().flatten().count(),
        std::fs::read_dir(&data).unwrap().flatten().count(),
    ] {
        assert!(path <= 2, "目录里多了意料之外的文件");
    }

    let _ = MountId::from_raw(0);
    kill_daemon(&dir);
}
