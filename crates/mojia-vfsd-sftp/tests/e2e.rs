//! 对着**真的 OpenSSH** 跑一遍：临时 sshd + 临时密钥 + 随机端口。
//!
//! 不改用户的任何东西：host key、authorized_keys、配置文件、pid 文件全在临时目录里，
//! 监听 127.0.0.1 的一个随机端口，测完就杀。
//!
//! 机器上没有 `/usr/sbin/sshd` 或它拒绝以当前用户身份运行时，测试**跳过**
//! （打印一行原因），而不是假装通过。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mojia_vfs_backend::{Backend, Ctx};
use mojia_vfs_proto::{
    AttrSet, BackendId, EntryKind, ErrorKind, MountSpec, MutateOp, OpenMode, VfsPath,
};

use mojia_vfsd_sftp::SftpBackend;

struct Sshd {
    child: Child,
    dir: PathBuf,
    port: u16,
}

impl Sshd {
    /// 起一个只监听 127.0.0.1 的临时 sshd；环境不允许时返回 `None`。
    fn start() -> Option<Self> {
        let sshd = ["/usr/sbin/sshd", "/usr/bin/sshd"]
            .iter()
            .find(|path| Path::new(path).exists())
            .copied()?;

        let dir = std::env::temp_dir().join(format!(
            "mojia-sftp-e2e-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).ok()?;

        // 两把密钥：一把给服务器，一把给客户端（私钥认证，不动用户口令）
        for name in ["host_key", "client_key", "other_key"] {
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

        // 端口：先占一个 0 端口拿到号码，再放开给 sshd
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
            listener.local_addr().ok()?.port()
        };

        let config = format!(
            "Port {port}\n\
             ListenAddress 127.0.0.1\n\
             HostKey {dir}/host_key\n\
             PidFile {dir}/sshd.pid\n\
             AuthorizedKeysFile {dir}/authorized_keys\n\
             StrictModes no\n\
             UsePAM no\n\
             PasswordAuthentication no\n\
             PubkeyAuthentication yes\n\
             Subsystem sftp internal-sftp\n\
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

        // 等它开始监听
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

fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| "root".to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_backend_against_a_real_sshd() {
    let Some(server) = Sshd::start() else {
        eprintln!("跳过：起不了临时 sshd（没有 /usr/sbin/sshd，或不允许以当前用户运行）");
        return;
    };

    // 服务器那边的"家目录"就是临时目录：把工作文件放在 sshd 能读的地方
    let work = server.dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("hello.txt"), b"hi from sshd").unwrap();
    std::fs::create_dir(work.join("sub")).unwrap();
    std::fs::write(work.join("sub/inner.txt"), b"inner").unwrap();

    let known_hosts = server.dir.join("known_hosts");
    let spec = MountSpec::new(BackendId::Sftp)
        .with("host", "127.0.0.1")
        .with("port", server.port.to_string())
        .with("user", user())
        // 每次测试一个独立的 known_hosts：绝不碰用户真的那份
        .with("known_hosts", known_hosts.to_string_lossy());
    let mut credentials = HashMap::new();
    credentials.insert(
        "key".to_string(),
        server.dir.join("client_key").to_string_lossy().into_owned(),
    );

    // 0) 默认 `host_key=strict`：不认识的主机**不连**（这是默认值，不是可选项）
    let error = match SftpBackend::connect(spec.clone(), &credentials).await {
        Ok(_) => panic!("不认识的服务器公钥必须拒绝"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::AuthFailed, "{error:?}");
    assert!(
        error.message.contains("known_hosts"),
        "拒绝理由要能指导用户：{}",
        error.message
    );

    // 0b) `accept-new`：不认识就记下来，然后连上
    let accept_new = spec.clone().with("host_key", "accept-new");
    // 连上就够：这个 backend 只为让 accept-new 真的去写 known_hosts
    SftpBackend::connect(accept_new, &credentials)
        .await
        .expect("accept-new 应该连得上");
    let recorded = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(
        recorded.contains("127.0.0.1"),
        "accept-new 必须真的写进 known_hosts：{recorded}"
    );

    // 0c) 记下来的 key 变了 → 拒绝（中间人的信号），而不是"再记一次"
    // 换一把**真的**别的 ed25519 key（同算法不同 key 才是"变了"）
    let other = std::fs::read_to_string(server.dir.join("other_key.pub")).unwrap();
    std::fs::write(
        &known_hosts,
        format!("[127.0.0.1]:{} {}\n", server.port, other.trim()),
    )
    .unwrap();
    let error =
        match SftpBackend::connect(spec.clone().with("host_key", "accept-new"), &credentials).await
        {
            Ok(_) => panic!("公钥变了必须拒绝"),
            Err(error) => error,
        };
    assert_eq!(error.kind, ErrorKind::AuthFailed, "{error:?}");
    assert!(
        error.message.contains("不一致"),
        "要说清楚是 key 变了：{}",
        error.message
    );

    // 0d) 换成服务器真的那把公钥 → 严格模式连上
    let host_pub = std::fs::read_to_string(server.dir.join("host_key.pub")).unwrap();
    let (kind, key) = host_pub.trim().split_once(' ').unwrap();
    let key = key.split_whitespace().next().unwrap();
    std::fs::write(
        &known_hosts,
        format!("[127.0.0.1]:{} {kind} {key}\n", server.port),
    )
    .unwrap();

    let backend = SftpBackend::connect(spec, &credentials)
        .await
        .expect("known_hosts 对得上就该连上");
    let cx = Ctx::new();

    // 能力：SFTP 没有回收站、没有事件，只有轮询
    assert!(!backend
        .caps()
        .write
        .contains(mojia_vfs_proto::WriteCaps::TRASH));
    assert!(backend.caps().watch.is_supported());

    let work_vp = VfsPath::new(work.to_str().unwrap()).unwrap();
    let hello = work_vp.join("hello.txt").unwrap();

    // 1) 属性
    let info = backend.query(&hello, AttrSet::ALL, &cx).await.unwrap();
    assert_eq!(info.name, "hello.txt");
    assert_eq!(info.kind, EntryKind::File);
    assert_eq!(info.size, Some(12));

    // 2) 枚举
    let mut sink = Collect::default();
    backend
        .enumerate(&work_vp, AttrSet::BASIC, &mut sink, &cx)
        .await
        .unwrap();
    let mut names: Vec<&str> = sink.rows.iter().map(|row| row.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["hello.txt", "sub"]);

    // 3) 打开并读：客户端拿到的是**真 fd**（socketpair 的另一端）
    let opening = backend.open(&hello, OpenMode::READ, &cx).await.unwrap();
    let mut file = std::fs::File::from(opening.fd);
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    assert_eq!(text, "hi from sshd");
    backend.close(opening.opened.handle).await;

    // 4) 建目录 / 改名 / 删除
    let dir_vp = work_vp.join("made").unwrap();
    backend
        .mutate(
            MutateOp::Mkdir {
                path: dir_vp.clone(),
            },
            &cx,
        )
        .await
        .unwrap();
    assert!(work.join("made").is_dir());

    let renamed = work_vp.join("renamed.txt").unwrap();
    backend
        .mutate(
            MutateOp::Rename {
                from: hello.clone(),
                to: renamed.clone(),
            },
            &cx,
        )
        .await
        .unwrap();
    assert!(work.join("renamed.txt").exists());

    // 改名之后 id 会变——这是 SFTP 的固有限制（docs/25 §3 C2）
    let after = backend.query(&renamed, AttrSet::BASIC, &cx).await.unwrap();
    assert_ne!(after.id, info.id, "SFTP 没有稳定 id，改名后 id 必须变");

    backend
        .mutate(MutateOp::Delete { path: renamed }, &cx)
        .await
        .unwrap();
    backend
        .mutate(MutateOp::Delete { path: dir_vp }, &cx)
        .await
        .unwrap();
    assert!(!work.join("renamed.txt").exists());

    // 4b) 复制/移动：复制 = 读+写（临时名后改名），移动 = 服务器侧 rename
    let mount = mojia_vfs_proto::MountId::from_raw(1);
    let source = work_vp.join("sub").unwrap().join("inner.txt").unwrap();
    let copied = work_vp.join("copied.txt").unwrap();
    let mut sink = Collect::default();
    let report = backend
        .transfer(
            &mojia_vfs_proto::TransferPlan {
                items: vec![mojia_vfs_proto::TransferItem {
                    from: mojia_vfs_proto::Location::new(mount, source.clone()),
                    to: mojia_vfs_proto::Location::new(mount, copied.clone()),
                }],
                mode: mojia_vfs_proto::TransferMode::Copy,
                on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
            },
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert_eq!(
        std::fs::read_to_string(work.join("copied.txt")).unwrap(),
        "inner"
    );

    // 撞名 + Rename → `copied (1).txt`
    let report = backend
        .transfer(
            &mojia_vfs_proto::TransferPlan {
                items: vec![mojia_vfs_proto::TransferItem {
                    from: mojia_vfs_proto::Location::new(mount, source.clone()),
                    to: mojia_vfs_proto::Location::new(mount, copied.clone()),
                }],
                mode: mojia_vfs_proto::TransferMode::Copy,
                on_conflict: mojia_vfs_proto::ConflictPolicy::Rename,
            },
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    match &report.items[0] {
        mojia_vfs_proto::TransferOutcome::Done { to, .. } => {
            assert_eq!(to.path.name(), Some("copied (1).txt"))
        }
        other => panic!("期望 Done，得到 {other:?}"),
    }
    assert!(work.join("copied (1).txt").exists());

    // 移动：源消失、目标在，且不搬字节
    let moved = work_vp.join("moved.txt").unwrap();
    let report = backend
        .transfer(
            &mojia_vfs_proto::TransferPlan {
                items: vec![mojia_vfs_proto::TransferItem {
                    from: mojia_vfs_proto::Location::new(mount, copied.clone()),
                    to: mojia_vfs_proto::Location::new(mount, moved.clone()),
                }],
                mode: mojia_vfs_proto::TransferMode::Move,
                on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
            },
            &mut sink,
            &cx,
        )
        .await
        .unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert!(!work.join("copied.txt").exists());
    assert!(work.join("moved.txt").exists());

    // 5) 回收站：明确不支持，而不是静默降级成永久删除
    assert_eq!(
        backend
            .mutate(
                MutateOp::Trash {
                    paths: vec![work_vp.join("sub").unwrap()],
                },
                &cx
            )
            .await
            .unwrap_err()
            .kind,
        mojia_vfs_proto::ErrorKind::NotSupported
    );
}

#[derive(Default)]
struct Collect {
    rows: Vec<mojia_vfs_proto::FileInfo>,
}

impl mojia_vfs_proto::Sink for Collect {
    fn rows(&mut self, rows: Vec<mojia_vfs_proto::FileInfo>) {
        self.rows.extend(rows);
    }
    fn progress(&mut self, _progress: mojia_vfs_proto::Progress) {}
    fn done(&mut self, _summary: mojia_vfs_proto::Summary) {}
    fn fail(&mut self, _error: mojia_vfs_proto::Error) {}
}
