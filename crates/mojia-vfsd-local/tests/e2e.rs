//! 端到端：**真的起一个 worker 进程**，通过 socket 说话。
//!
//! 单元测试验的是"后端对文件系统做得对"，这里验的是另一件事：
//! 进程起来、socket 建出来（权限 0600）、argv 解析、协议握手、fd 真的跨进程传过来。
//! 这四件事任何一个坏了，前面所有测试都还是绿的。

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mojia_vfs_backend::io as raw;
use mojia_vfs_proto::{AttrSet, Frame, Message, MountId, OpenMode, ReqId, VfsPath, WriteCaps};

struct Worker {
    child: Child,
    socket: PathBuf,
    /// 被枚举的目录（和 socket 分开：socket 自己也是目录里的一个条目）
    dir: PathBuf,
}

impl Worker {
    fn start() -> Self {
        // 两个测试并行跑，目录必须互不相同（否则 drop 时互相删掉对方的 socket）
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let uniq = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("mojia-vfs-e2e-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("data");
        let sockdir = root.join("sock");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&sockdir).unwrap();
        let socket = sockdir.join("m42.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_mojia-vfsd-local"))
            .arg("--socket")
            .arg(&socket)
            .arg("--mount")
            .arg("42")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("worker 起不来");
        Self { child, socket, dir }
    }

    /// 等 socket 出现并且能连上（worker 起来需要几毫秒）。
    fn connect(&self) -> UnixStream {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) = UnixStream::connect(&self.socket) {
                return s;
            }
            if Instant::now() > deadline {
                panic!("10 秒内没连上 {}", self.socket.display());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(root) = self.dir.parent() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

/// 最小的客户端：只会发一帧、收一帧（客户端库还没写）。
struct Client {
    stream: UnixStream,
    pending: Vec<u8>,
    fds: Vec<OwnedFd>,
}

impl Client {
    fn new(stream: UnixStream) -> Self {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        Self {
            stream,
            pending: Vec::new(),
            fds: Vec::new(),
        }
    }

    fn send(&self, req: ReqId, message: Message) {
        let bytes = Frame::new(req, message).encode().unwrap();
        raw::send_all(self.stream.as_raw_fd(), &bytes, &[]).unwrap();
    }

    fn recv(&mut self) -> (Frame, Vec<OwnedFd>) {
        loop {
            if let Some((frame, used)) = Frame::decode(&self.pending).unwrap() {
                self.pending.drain(..used);
                return (frame, std::mem::take(&mut self.fds));
            }
            let mut buf = [0u8; 64 * 1024];
            let mut fds = Vec::new();
            let n = raw::recv_once(self.stream.as_raw_fd(), &mut buf, &mut fds)
                .expect("读 socket 失败");
            assert!(n > 0, "worker 把连接关了");
            self.pending.extend_from_slice(&buf[..n]);
            self.fds.extend(fds);
        }
    }
}

fn vp(p: &Path) -> VfsPath {
    VfsPath::new(p.to_str().unwrap()).unwrap()
}

#[test]
fn worker_process_speaks_the_protocol_end_to_end() {
    let w = Worker::start();
    std::fs::write(w.dir.join("hello.txt"), b"hi there").unwrap();
    std::fs::create_dir(w.dir.join("sub")).unwrap();

    let mut c = Client::new(w.connect());

    // 1) 握手：拿到 mount id 与能力
    c.send(ReqId::new(1), Message::Hello { proto: 1 });
    let (f, _) = c.recv();
    let caps = match f.message {
        Message::HelloReply { mount, caps, .. } => {
            assert_eq!(mount, MountId::from_raw(42));
            caps
        }
        other => panic!("期望 HelloReply，得到 {other:?}"),
    };
    assert!(caps.write.contains(WriteCaps::CREATE));
    // 能力在枚举之前就到手了（docs/25 §5.4）
    assert!(caps.seek.can_seek());

    // 2) 枚举真实目录
    c.send(
        ReqId::new(2),
        Message::Enumerate {
            path: vp(&w.dir),
            attrs: AttrSet::BASIC,
        },
    );
    let mut names = Vec::new();
    loop {
        let (f, _) = c.recv();
        match f.message {
            Message::Rows { rows } => names.extend(rows.into_iter().map(|r| r.name)),
            Message::End { .. } => break,
            Message::Fail { error } => panic!("枚举失败：{error}"),
            other => panic!("枚举期间收到 {other:?}"),
        }
    }
    names.sort();
    assert_eq!(names, ["hello.txt", "sub"]);

    // 3) 打开文件：fd 跨进程传过来，内容直接读
    c.send(
        ReqId::new(3),
        Message::Open {
            path: vp(&w.dir.join("hello.txt")),
            mode: OpenMode::READ,
        },
    );
    let (f, fds) = c.recv();
    let opened = match f.message {
        Message::Opened { opened } => opened,
        other => panic!("期望 Opened，得到 {other:?}"),
    };
    assert!(opened.rights.contains(mojia_vfs_proto::Rights::READ));
    assert_eq!(fds.len(), 1, "Opened 必须带一条 fd");
    let mut s = String::new();
    let mut file = std::fs::File::from(fds.into_iter().next().unwrap());
    file.read_to_string(&mut s).unwrap();
    assert_eq!(s, "hi there");

    // 4) 关闭 + 心跳
    c.send(
        ReqId::new(4),
        Message::Close {
            handle: opened.handle,
        },
    );
    c.send(ReqId::new(5), Message::Ping { nonce: 7 });
    let (f, _) = c.recv();
    assert!(matches!(f.message, Message::Pong { nonce: 7 }));
}

#[test]
fn socket_is_not_readable_by_other_users() {
    use std::os::unix::fs::PermissionsExt;
    let w = Worker::start();
    // 等到 worker 真的建出 socket
    let _ = w.connect();
    let mode = std::fs::metadata(&w.socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "数据面 socket 只能本人可读写");
}
