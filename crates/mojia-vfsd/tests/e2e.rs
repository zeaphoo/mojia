//! 端到端：`vfsd` 拉起 worker，客户端拿到 socket 后直连 worker。
//!
//! 这条链路是整个架构的主干（`docs/25` §4.2）：
//!
//! ```text
//! 客户端 ──控制面──▶ vfsd ──spawn──▶ worker
//!    └────────数据面（直连）──────────▲
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mojia_vfs_backend::io as raw;
use mojia_vfs_proto::{
    AttrSet, BackendId, ControlBody, ControlFrame, Frame, Message, MountId, MountSpec, OpenMode,
    ReqId, VfsPath,
};

struct Env {
    child: Child,
    dir: PathBuf,
}

/// worker 不在 `vfsd` 的依赖里（那是刻意的：权威不链接后端），所以测试要自己
/// 确保它被编出来，再把路径交给 `vfsd`。
fn ensure_worker() -> PathBuf {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_mojia-vfsd"))
        .parent()
        .unwrap()
        .to_path_buf();
    let worker = bin_dir.join("mojia-vfsd-local");
    if !worker.exists() {
        let st = Command::new(env!("CARGO"))
            .args(["build", "-p", "mojia-vfsd-local"])
            .status()
            .expect("跑不了 cargo build");
        assert!(st.success(), "编不出 mojia-vfsd-local");
    }
    worker
}

impl Env {
    fn start() -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let uniq = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("mojia-vfsd-e2e-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let worker = ensure_worker();
        let child = Command::new(env!("CARGO_BIN_EXE_mojia-vfsd"))
            .arg("--socket-dir")
            .arg(&root)
            .arg("--worker")
            .arg(&worker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("vfsd 起不来");
        Self { child, dir: root }
    }

    fn control_path(&self) -> PathBuf {
        self.dir.join("vfsd.sock")
    }

    fn control(&self) -> Control {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) = UnixStream::connect(self.control_path()) {
                s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                return Control {
                    reader: BufReader::new(s.try_clone().unwrap()),
                    writer: s,
                };
            }
            if Instant::now() > deadline {
                panic!("10 秒内没连上 vfsd");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Control {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Control {
    fn call(&mut self, req: ReqId, body: ControlBody) -> ControlBody {
        let line = ControlFrame::new(req, body).encode();
        self.writer.write_all(line.as_bytes()).unwrap();
        self.writer.write_all(b"\n").unwrap();
        self.writer.flush().unwrap();
        let mut buf = String::new();
        self.reader.read_line(&mut buf).unwrap();
        assert!(!buf.is_empty(), "vfsd 把连接关了");
        ControlFrame::decode(buf.trim_end()).unwrap().body
    }
}

fn local_spec() -> MountSpec {
    MountSpec::new(BackendId::Local)
}

fn vp(p: &Path) -> VfsPath {
    VfsPath::new(p.to_str().unwrap()).unwrap()
}

#[test]
fn mount_spawns_a_worker_and_the_client_talks_to_it_directly() {
    let env = Env::start();
    std::fs::write(env.dir.join("data.txt"), b"from disk").unwrap();
    let mut ctl = env.control();

    // 1) 握手
    assert_eq!(
        ctl.call(ReqId::new(1), ControlBody::Hello { proto: 1 }),
        ControlBody::HelloReply { proto: 1 }
    );

    // 2) 一开始没有挂载
    match ctl.call(ReqId::new(2), ControlBody::ListMounts) {
        ControlBody::Mounts { entries } => assert!(entries.is_empty()),
        other => panic!("期望 Mounts，得到 {other:?}"),
    }

    // 3) 挂载：vfsd 拉起 worker，把 socket 交给我们
    let (id, socket, caps) = match ctl.call(
        ReqId::new(3),
        ControlBody::Mount {
            spec: local_spec(),
            credentials: Default::default(),
        },
    ) {
        ControlBody::MountAdded {
            id, socket, caps, ..
        } => (id, socket, caps),
        other => panic!("期望 MountAdded，得到 {other:?}"),
    };
    assert_eq!(id, MountId::from_raw(1));
    assert!(socket.exists(), "worker 的 socket 该已经建好");
    assert!(caps.seek.can_seek(), "能力必须随 MountAdded 一起回来");

    // 4) 同一个 spec 再挂一次：复用，不重复 spawn
    match ctl.call(
        ReqId::new(4),
        ControlBody::Mount {
            spec: local_spec(),
            credentials: Default::default(),
        },
    ) {
        ControlBody::MountAdded { id: again, .. } => assert_eq!(again, id),
        other => panic!("期望 MountAdded，得到 {other:?}"),
    }

    // 5) 客户端**直连 worker**：握手 + 枚举
    let data = UnixStream::connect(&socket).unwrap();
    data.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut client = DataClient {
        stream: data,
        pending: Vec::new(),
        fds: Vec::new(),
    };
    client.send(ReqId::new(1), Message::Hello { proto: 1 });
    let (f, _) = client.recv();
    match f.message {
        Message::HelloReply { mount, .. } => {
            assert_eq!(mount, id, "数据面的 mount id 必须与控制面一致")
        }
        other => panic!("期望 HelloReply，得到 {other:?}"),
    }

    client.send(
        ReqId::new(2),
        Message::Enumerate {
            path: vp(&env.dir),
            attrs: AttrSet::BASIC,
        },
    );
    let mut names = Vec::new();
    loop {
        let (f, _) = client.recv();
        match f.message {
            Message::Rows { rows } => names.extend(rows.into_iter().map(|r| r.name)),
            Message::End { .. } => break,
            other => panic!("枚举期间收到 {other:?}"),
        }
    }
    assert!(names.contains(&"data.txt".to_string()), "{names:?}");

    // 6) 打开文件：fd 直接从 worker 过来
    client.send(
        ReqId::new(3),
        Message::Open {
            path: vp(&env.dir.join("data.txt")),
            mode: OpenMode::READ,
        },
    );
    let (f, fds) = client.recv();
    assert!(matches!(f.message, Message::Opened { .. }));
    let mut s = String::new();
    std::fs::File::from(fds.into_iter().next().expect("该有一条 fd"))
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "from disk");

    // 7) 卸载：worker 被杀掉，socket 消失
    match ctl.call(
        ReqId::new(5),
        ControlBody::Unmount {
            spec: local_spec(),
            force: true,
        },
    ) {
        ControlBody::MountRemoved { id: gone, .. } => assert_eq!(gone, id),
        other => panic!("期望 MountRemoved，得到 {other:?}"),
    }
    assert!(!socket.exists(), "worker 的 socket 该被清掉");
}

#[test]
fn mount_table_survives_and_unmount_is_idempotent_in_effect() {
    let env = Env::start();
    let mut ctl = env.control();
    let id = match ctl.call(
        ReqId::new(1),
        ControlBody::Mount {
            spec: local_spec(),
            credentials: Default::default(),
        },
    ) {
        ControlBody::MountAdded { id, .. } => id,
        other => panic!("期望 MountAdded，得到 {other:?}"),
    };

    match ctl.call(ReqId::new(2), ControlBody::ListMounts) {
        ControlBody::Mounts { entries } => {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].id, id);
        }
        other => panic!("期望 Mounts，得到 {other:?}"),
    }

    // 再挂一次拿到同一个 id（书签/历史重开同一个连接）
    match ctl.call(
        ReqId::new(3),
        ControlBody::Mount {
            spec: local_spec(),
            credentials: Default::default(),
        },
    ) {
        ControlBody::MountAdded { id: same, .. } => assert_eq!(same, id),
        other => panic!("期望 MountAdded，得到 {other:?}"),
    }

    // 卸载之后再挂：**新 id**（旧 id 不该被复用，否则旧客户端会接到新挂载上）
    let _ = ctl.call(
        ReqId::new(4),
        ControlBody::Unmount {
            spec: local_spec(),
            force: false,
        },
    );
    match ctl.call(
        ReqId::new(5),
        ControlBody::Mount {
            spec: local_spec(),
            credentials: Default::default(),
        },
    ) {
        ControlBody::MountAdded { id: fresh, .. } => assert_ne!(fresh, id),
        other => panic!("期望 MountAdded，得到 {other:?}"),
    }
}

#[test]
fn unknown_backend_and_eject_are_refused_clearly() {
    let env = Env::start();
    let mut ctl = env.control();

    let spec = MountSpec::new(BackendId::Sftp).with("host", "nas");
    // 这个测试给 vfsd 传了 `--worker <local>`，所以 sftp 会真的去 spawn 它；
    // vfsd 必须在握手时发现"worker 说自己是 local"，而不是把本地文件系统
    // 冒充成 sftp 交出去。
    match ctl.call(
        ReqId::new(1),
        ControlBody::Mount {
            spec,
            credentials: Default::default(),
        },
    ) {
        ControlBody::Error { error } => {
            assert_eq!(error.kind, mojia_vfs_proto::ErrorKind::Other);
            assert!(error.message.contains("后端"), "{}", error.message);
        }
        other => panic!("期望 Error，得到 {other:?}"),
    }

    match ctl.call(ReqId::new(2), ControlBody::Eject { spec: local_spec() }) {
        ControlBody::Error { error } => {
            assert_eq!(error.kind, mojia_vfs_proto::ErrorKind::NotSupported);
            assert!(error.message.contains("udisks"), "{}", error.message);
        }
        other => panic!("期望 Error，得到 {other:?}"),
    }

    // 卸载一个不存在的挂载
    match ctl.call(
        ReqId::new(3),
        ControlBody::Unmount {
            spec: local_spec(),
            force: false,
        },
    ) {
        ControlBody::Error { error } => {
            assert_eq!(error.kind, mojia_vfs_proto::ErrorKind::NotFound)
        }
        other => panic!("期望 Error，得到 {other:?}"),
    }
}

#[test]
fn second_vfsd_instance_exits_instead_of_fighting() {
    let env = Env::start();
    let _ctl = env.control(); // 确保第一个已经起来了

    let second = Command::new(env!("CARGO_BIN_EXE_mojia-vfsd"))
        .arg("--socket-dir")
        .arg(&env.dir)
        .arg("--worker")
        .arg(ensure_worker())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut second = second;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(st) = second.try_wait().unwrap() {
            assert!(st.success(), "第二个实例该安静退出");
            break;
        }
        assert!(Instant::now() < deadline, "第二个实例该在 5 秒内退出");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct DataClient {
    stream: UnixStream,
    pending: Vec<u8>,
    fds: Vec<std::os::fd::OwnedFd>,
}

impl DataClient {
    fn send(&self, req: ReqId, message: Message) {
        let bytes = Frame::new(req, message).encode().unwrap();
        raw::send_all(self.stream.as_raw_fd(), &bytes, &[]).unwrap();
    }

    fn recv(&mut self) -> (Frame, Vec<std::os::fd::OwnedFd>) {
        loop {
            if let Some((frame, used)) = Frame::decode(&self.pending).unwrap() {
                self.pending.drain(..used);
                return (frame, std::mem::take(&mut self.fds));
            }
            let mut buf = [0u8; 64 * 1024];
            let mut fds = Vec::new();
            let n = raw::recv_once(self.stream.as_raw_fd(), &mut buf, &mut fds).unwrap();
            assert!(n > 0, "worker 把连接关了");
            self.pending.extend_from_slice(&buf[..n]);
            self.fds.extend(fds);
        }
    }
}
