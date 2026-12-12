//! `mojia-vfsd` —— 唯一权威。
//!
//! 它**只做四件事**（`docs/25` §4.2）：
//!
//! 1. 维护挂载表（`MountSpec` ⇄ `MountId`）；
//! 2. 拉起/回收 worker 进程；
//! 3. 转发凭据请求（弹窗在调用方进程，守护进程不碰 GTK）；
//! 4. 跨 mount 的 `transfer`/`materialize` 协调（V3）。
//!
//! **它不做 I/O**：客户端拿到 `MountAdded.socket` 之后直连 worker。这条分界的理由
//! 很实际——`/home` 可能挂在 NFS/CIFS 上，一个卡死的 `stat` 不能把"挂载表"这个
//! 权威也拖死。
//!
//! ## 会话内单实例
//!
//! 两个 `vfsd` 同时活着会让同一个 spec 有两个 `MountId`，客户端之间的句柄就对不上。
//! 所以启动时：能连上已有 socket → 直接退出（0）；连不上 → 清掉死文件再 bind。
//! bind 之后还要确认"路径上的 inode 就是我"——两个实例同时抢时，输的那个自己退出。

use std::collections::BTreeMap;
use std::io;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mojia_vfs_proto::{
    BackendId, Caps, ControlBody, ControlFrame, Error, ErrorKind, Frame, Message, MountEntry,
    MountId, MountSpec, ReqId, PROTO_VERSION,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;

/// 等 worker 起来 + 握手的上限。
const READY_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Daemon {
    dir: PathBuf,
    /// `--worker` 覆盖：给了就所有后端都用它（测试/非常规安装）。
    worker: Option<PathBuf>,
    state: Mutex<State>,
}

struct State {
    next_id: u64,
    mounts: Vec<Mount>,
}

struct Mount {
    id: MountId,
    spec: MountSpec,
    caps: Caps,
    socket: PathBuf,
    child: Option<Child>,
}

impl Mount {
    fn entry(&self) -> MountEntry {
        MountEntry {
            id: self.id,
            spec: self.spec.clone(),
            caps: self.caps.clone(),
            socket: self.socket.clone(),
        }
    }
}

impl Daemon {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            worker: None,
            state: Mutex::new(State {
                next_id: 0,
                mounts: Vec::new(),
            }),
        }
    }

    /// 覆盖 worker 路径（测试/非常规安装）。
    pub fn with_worker(mut self, path: impl Into<PathBuf>) -> Self {
        self.worker = Some(path.into());
        self
    }

    /// 后端 → worker 可执行文件。
    ///
    /// 约定：`local` 用 `mojia-vfsd-local`，其余用 `mojia-vfsd-<backend>`
    /// （`mojia-vfsd-sftp`、`mojia-vfsd-smb` …）。这样加一个后端只需要加一个 crate，
    /// `vfsd` 不认识任何后端细节（`docs/25` §8.1）。
    fn worker_for(&self, backend: &BackendId) -> PathBuf {
        if let Some(worker) = &self.worker {
            return worker.clone();
        }
        worker_path(&format!("mojia-vfsd-{backend}"))
    }

    pub fn socket_path(&self) -> PathBuf {
        self.dir.join("vfsd.sock")
    }

    /// 建目录、bind、接受连接。返回 `Ok(())` 表示"已经有一个 vfsd 在跑"。
    pub async fn serve(self: std::sync::Arc<Self>) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        let path = self.socket_path();

        // 单实例靠 flock，不靠"能不能连上"：后者在实例刚崩、socket 文件还躺着时
        // 会误判；flock 在进程死掉时由内核释放，天然处理这种情况。
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("vfsd.lock"))?;
        let rc = unsafe {
            libc::flock(
                std::os::fd::AsRawFd::as_raw_fd(&lock),
                libc::LOCK_EX | libc::LOCK_NB,
            )
        };
        if rc != 0 {
            // 已经有一个活的 vfsd
            return Ok(());
        }
        // 锁活到 `serve` 结束（进程退出时内核自动放）
        let _lock = lock;

        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

        loop {
            let (stream, _) = listener.accept().await?;
            let daemon = self.clone();
            tokio::spawn(async move {
                if let Err(e) = daemon.serve_conn(stream).await {
                    if e.kind() != io::ErrorKind::UnexpectedEof
                        && e.kind() != io::ErrorKind::ConnectionReset
                    {
                        eprintln!("mojia-vfsd: 连接结束：{e}");
                    }
                }
            });
        }
    }

    async fn serve_conn(&self, stream: UnixStream) -> io::Result<()> {
        let (r, mut w) = stream.into_split();
        let mut lines = BufReader::new(r).lines();
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            let reply = match ControlFrame::decode(&line) {
                Ok(frame) => self.handle(frame).await,
                Err(e) => Some(ControlFrame::new(
                    ReqId::NONE,
                    ControlBody::Error {
                        error: Error::new(ErrorKind::Other, format!("控制面 JSON 解不开：{e}")),
                    },
                )),
            };
            if let Some(reply) = reply {
                w.write_all(reply.encode().as_bytes()).await?;
                w.write_all(b"\n").await?;
                w.flush().await?;
            }
        }
        Ok(())
    }

    async fn handle(&self, frame: ControlFrame) -> Option<ControlFrame> {
        let req = frame.req;
        let reply = |body: ControlBody| Some(ControlFrame::new(req, body));
        let fail = |kind: ErrorKind, msg: &str| {
            reply(ControlBody::Error {
                error: Error::new(kind, msg),
            })
        };

        match frame.body {
            ControlBody::Hello { proto } => {
                if proto > PROTO_VERSION {
                    return fail(
                        ErrorKind::NotSupported,
                        &format!("客户端控制面 v{proto}，vfsd 只到 v{PROTO_VERSION}"),
                    );
                }
                reply(ControlBody::HelloReply {
                    proto: PROTO_VERSION,
                })
            }
            ControlBody::ListMounts => {
                let st = self.state.lock().await;
                reply(ControlBody::Mounts {
                    entries: st.mounts.iter().map(Mount::entry).collect(),
                })
            }
            ControlBody::Mount { spec, credentials } => match self.mount(&spec, &credentials).await
            {
                Ok(entry) => reply(ControlBody::MountAdded {
                    id: entry.id,
                    spec: entry.spec,
                    caps: entry.caps,
                    socket: entry.socket,
                }),
                Err(e) => reply(ControlBody::Error { error: e }),
            },
            ControlBody::Unmount { spec, force } => match self.unmount(&spec, force).await {
                Ok(id) => reply(ControlBody::MountRemoved {
                    id,
                    reason: "requested".into(),
                }),
                Err(e) => reply(ControlBody::Error { error: e }),
            },
            ControlBody::Eject { .. } => fail(
                ErrorKind::NotSupported,
                "卷的弹出由 mojia-udisks 负责，不经过 VFS",
            ),
            ControlBody::Credentials { .. } => fail(ErrorKind::NotSupported, "本地后端不需要凭据"),
            // 客户端发来"回答"类消息：协议用错了
            other => fail(ErrorKind::Other, &format!("vfsd 不接受 {other:?}")),
        }
    }

    /// 有就复用，没有就 spawn。**幂等**：同一 spec 并发 `Mount` 只起一个 worker。
    async fn mount(
        &self,
        spec: &MountSpec,
        credentials: &BTreeMap<String, String>,
    ) -> Result<MountEntry, Error> {
        let mut st = self.state.lock().await;

        if let Some(m) = st.mounts.iter().find(|m| spec.matches(&m.spec)) {
            return Ok(m.entry());
        }
        let worker = self.worker_for(&spec.backend);

        st.next_id += 1;
        let id = MountId::from_raw(st.next_id);
        let socket = self.dir.join(format!("{id}.sock"));
        let _ = std::fs::remove_file(&socket);

        // 凭据走一条匿名管道（fd 3）：不进 argv（`/proc/<pid>/cmdline` 人人可读），
        // 也不进环境变量（子进程会继承给它的子进程）。
        let (mut cred_writer, cred_reader) = pipe()?;
        let reader_fd = cred_reader.as_raw_fd();
        let mut command = Command::new(&worker);
        command
            .arg("--socket")
            .arg(&socket)
            .arg("--mount")
            .arg(id.raw().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("MOJIA_VFS_CREDENTIALS_FD", "3")
            // spec（主机/用户/端口）不是秘密，但也没理由挂在 cmdline 上
            .env(
                "MOJIA_VFS_SPEC",
                serde_json::to_string(spec).unwrap_or_default(),
            );
        // SAFETY: `dup2` 是 async-signal-safe 的；`reader_fd` 在 exec 前一直有效。
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(reader_fd, 3) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|e| {
            Error::new(
                ErrorKind::Io,
                format!("起不了 worker {}：{e}", worker.display()),
            )
        })?;

        // 凭据写进管道后立刻关闭：worker 读一次就够，不需要长期通道。
        {
            let payload = serde_json::to_vec(credentials).unwrap_or_else(|_| b"{}".to_vec());
            let _ = cred_writer.write_all(&payload);
            let _ = cred_writer.flush();
        }
        drop(cred_writer);

        let caps = match probe(&socket, id, spec, READY_TIMEOUT).await {
            Ok(caps) => caps,
            Err(e) => {
                terminate(&mut child);
                let _ = std::fs::remove_file(&socket);
                return Err(e);
            }
        };

        st.mounts.push(Mount {
            id,
            spec: spec.clone(),
            caps: caps.clone(),
            socket: socket.clone(),
            child: Some(child),
        });
        Ok(MountEntry {
            id,
            spec: spec.clone(),
            caps,
            socket,
        })
    }

    async fn unmount(&self, spec: &MountSpec, _force: bool) -> Result<MountId, Error> {
        let mut st = self.state.lock().await;
        let idx = st
            .mounts
            .iter()
            .position(|m| spec.matches(&m.spec))
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "没有这个挂载"))?;
        let mut m = st.mounts.remove(idx);
        if let Some(mut child) = m.child.take() {
            terminate(&mut child);
        }
        // worker 正常退出时会删 socket；被 SIGTERM 杀掉时不会
        let _ = std::fs::remove_file(&m.socket);
        Ok(m.id)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // 权威死了，worker 不该变成孤儿
        if let Ok(mut st) = self.state.try_lock() {
            for m in st.mounts.iter_mut() {
                if let Some(mut child) = m.child.take() {
                    terminate(&mut child);
                }
                let _ = std::fs::remove_file(&m.socket);
            }
        }
    }
}

/// 连 worker 做一次 `Hello` 握手，拿回 `Caps`。
///
/// 顺带验证"worker 说的 mount id 就是我要的那个"——`vfsd` 与 worker 的编号不一致
/// 会让客户端把句柄发到错误的进程。
async fn probe(
    socket: &Path,
    expect: MountId,
    spec: &MountSpec,
    timeout: Duration,
) -> Result<Caps, Error> {
    let deadline = Instant::now() + timeout;
    let stream = loop {
        match UnixStream::connect(socket).await {
            Ok(s) => break s,
            Err(e) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = e;
            }
            Err(e) => {
                return Err(Error::new(
                    ErrorKind::Io,
                    format!("worker 没起来（{}）：{e}", socket.display()),
                ))
            }
        }
    };

    let (mut r, mut w) = stream.into_split();
    let bytes = Frame::new(
        ReqId::new(1),
        Message::Hello {
            proto: PROTO_VERSION,
        },
    )
    .encode()
    .map_err(|e| Error::new(ErrorKind::Other, e.to_string()))?;
    w.write_all(&bytes)
        .await
        .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let n = tokio::time::timeout(left, r.read(&mut chunk))
            .await
            .map_err(|_| Error::new(ErrorKind::Timeout, "worker 握手超时"))?
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        if n == 0 {
            return Err(Error::new(ErrorKind::Io, "worker 在握手时关掉了连接"));
        }
        buf.extend_from_slice(&chunk[..n]);
        match Frame::decode(&buf) {
            Ok(Some((frame, _))) => match frame.message {
                Message::HelloReply {
                    caps,
                    mount,
                    spec: worker_spec,
                    ..
                } => {
                    if mount != expect {
                        return Err(Error::new(
                            ErrorKind::Other,
                            format!("worker 的 mount id 是 {mount}，要的是 {expect}"),
                        ));
                    }
                    // worker 报告的后端必须就是请求的那个：`--worker` 覆盖、
                    // 装错二进制、或客户端发错 spec，都会在这里被拦下，
                    // 而不是让一个"本地 worker"去冒充 sftp。
                    if worker_spec.backend != spec.backend {
                        return Err(Error::new(
                            ErrorKind::Other,
                            format!(
                                "worker 的后端是 {}，要的是 {}",
                                worker_spec.backend, spec.backend
                            ),
                        ));
                    }
                    return Ok(caps);
                }
                Message::Fail { error } => return Err(error),
                other => {
                    return Err(Error::new(
                        ErrorKind::Other,
                        format!("握手时收到 {other:?}"),
                    ))
                }
            },
            Ok(None) => continue,
            Err(e) => return Err(Error::new(ErrorKind::Other, e.to_string())),
        }
    }
}

/// 一条匿名管道：读端给 worker（fd 3），写端留给 `vfsd`。
fn pipe() -> std::io::Result<(std::fs::File, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let reader = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let writer = unsafe { std::fs::File::from_raw_fd(fds[1]) };
    Ok((writer, reader))
}

/// 先礼后兵：SIGTERM，两秒不走就 SIGKILL，最后 `wait` 收尸（不留僵尸）。
fn terminate(child: &mut Child) {
    let pid = child.id() as i32;
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => break,
        }
    }
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    let _ = child.wait();
}

/// worker 可执行文件：优先同级目录（安装后 / `cargo test` 都成立），否则交给 `PATH`。
fn worker_path(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(name);
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_path_prefers_sibling_binary() {
        // 测试跑在 target/debug/deps/ 下，同级没有 worker —— 退回 PATH 形式的名字
        let p = worker_path("mojia-vfsd-local");
        assert!(
            p.components().count() == 1 || p.exists(),
            "worker 路径要么是 PATH 名，要么真实存在：{}",
            p.display()
        );
    }

    #[test]
    fn socket_paths_live_under_the_given_dir() {
        let d = Daemon::new("/run/user/1000/mojia-vfs");
        assert_eq!(
            d.socket_path(),
            PathBuf::from("/run/user/1000/mojia-vfs/vfsd.sock")
        );
    }
}
