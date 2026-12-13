//! 对着**真的 Samba** 跑一遍：临时 `smb.conf` + 临时共享目录 + 随机端口。
//!
//! 不改系统配置：`private dir`/`lock`/`state`/`cache`/`pid` 全在临时目录里，
//! 只监听 127.0.0.1，测完就杀。
//!
//! 机器上没有 `smbd` 或它拒绝以当前用户身份运行时，测试**跳过**（打印原因），
//! 而不是假装通过。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mojia_vfs_backend::{Backend, Ctx};
use mojia_vfs_proto::{
    AttrSet, BackendId, EntryKind, ErrorKind, MountSpec, MutateOp, OpenMode, Sink, VfsPath,
};

use mojia_vfsd_smb::SmbBackend;

struct Samba {
    child: Child,
    root: PathBuf,
    work: PathBuf,
    port: u16,
    share: String,
}

impl Samba {
    fn start() -> Option<Self> {
        let smbd = ["/usr/sbin/smbd", "/usr/bin/smbd"]
            .iter()
            .find(|path| Path::new(path).exists())
            .copied()?;

        let root = std::env::temp_dir().join(format!(
            "mojia-smb-e2e-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let work = root.join("work");
        for dir in [
            root.clone(),
            work.clone(),
            root.join("lock"),
            root.join("state"),
            root.join("cache"),
            root.join("private"),
            root.join("pid"),
        ] {
            std::fs::create_dir_all(dir).ok()?;
        }

        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
            listener.local_addr().ok()?.port()
        };
        let user = std::env::var("USER").unwrap_or_else(|_| "nobody".to_string());
        let share = "mojia".to_string();

        let config = format!(
            "[global]\n\
             workgroup = WORKGROUP\n\
             server role = standalone server\n\
             smb ports = {port}\n\
             interfaces = 127.0.0.1\n\
             bind interfaces only = yes\n\
             map to guest = bad user\n\
             guest account = {user}\n\
             pid directory = {root}/pid\n\
             lock directory = {root}/lock\n\
             state directory = {root}/state\n\
             cache directory = {root}/cache\n\
             private dir = {root}/private\n\
             log file = {root}/log\n\
             max log size = 0\n\
             server min protocol = SMB2\n\
             load printers = no\n\
             printing = bsd\n\
             disable spoolss = yes\n\
             ncalrpc dir = {root}/ncalrpc\n\
             \n\
             [{share}]\n\
             path = {work}\n\
             read only = no\n\
             guest ok = yes\n\
             browseable = yes\n\
             force user = {user}\n",
            root = root.display(),
            work = work.display(),
        );
        std::fs::write(root.join("smb.conf"), config).ok()?;
        std::fs::create_dir_all(root.join("ncalrpc")).ok()?;

        let child = Command::new(smbd)
            .arg("--foreground")
            .arg("--no-process-group")
            .arg("-s")
            .arg(root.join("smb.conf"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;

        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Some(Self {
                    child,
                    root,
                    work,
                    port,
                    share,
                });
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Samba {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_backend_against_a_real_samba() {
    let Some(server) = Samba::start() else {
        eprintln!("跳过：起不了临时 smbd（没有 /usr/sbin/smbd，或不允许以当前用户运行）");
        return;
    };
    std::fs::write(server.work.join("hello.txt"), b"hi from samba").unwrap();
    std::fs::create_dir(server.work.join("sub")).unwrap();

    let spec = MountSpec::new(BackendId::Smb)
        .with("host", "127.0.0.1")
        .with("port", server.port.to_string())
        .with("share", server.share.clone());
    // guest 共享：空用户名 + 空口令
    let backend = SmbBackend::connect(spec, &HashMap::new())
        .await
        .expect("连不上临时 Samba");
    let cx = Ctx::new();

    let root = VfsPath::root();
    let hello = root.join("hello.txt").unwrap();

    // 1) 属性
    let info = backend.query(&hello, AttrSet::ALL, &cx).await.unwrap();
    assert_eq!(info.name, "hello.txt");
    assert_eq!(info.kind, EntryKind::File);
    assert_eq!(info.size, Some(13));

    // 2) 枚举
    let mut sink = Collect::default();
    backend
        .enumerate(&root, AttrSet::BASIC, &mut sink, &cx)
        .await
        .unwrap();
    let mut names: Vec<&str> = sink.rows.iter().map(|row| row.name.as_str()).collect();
    names.sort();
    assert!(names.contains(&"hello.txt"), "{names:?}");

    // 3) 打开并读：客户端拿到的是真 fd
    let opening = backend.open(&hello, OpenMode::READ, &cx).await.unwrap();
    let mut file = std::fs::File::from(opening.fd);
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    assert_eq!(text, "hi from samba");
    backend.close(opening.opened.handle).await;

    // 4) 建目录 / 改名 / 删除
    let made = root.join("made").unwrap();
    backend
        .mutate(MutateOp::Mkdir { path: made.clone() }, &cx)
        .await
        .unwrap();
    assert!(server.work.join("made").is_dir());

    let renamed = root.join("renamed.txt").unwrap();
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
    assert!(server.work.join("renamed.txt").exists());

    // **SMB 的 id 是真的**：改名之后还是同一个
    let after = backend.query(&renamed, AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(
        after.id, info.id,
        "SMB 有服务器侧 index_number，改名不换身份"
    );

    // 5) 写：新建文件，再从服务器侧确认内容
    let fresh = root.join("sub").unwrap().join("written.txt").unwrap();
    let out = backend
        .open(
            &fresh,
            OpenMode::WRITE | OpenMode::CREATE | OpenMode::TRUNCATE,
            &cx,
        )
        .await
        .expect("新建文件应当成功");
    {
        use std::io::Write;
        let mut handle = std::fs::File::from(out.fd.try_clone().unwrap());
        handle.write_all(b"written through smb").unwrap();
        handle.flush().unwrap();
    }
    backend.close(out.opened.handle).await;
    // 泵是异步的：给它一点时间把字节送到服务器
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if std::fs::read_to_string(server.work.join("sub/written.txt"))
            .map(|text| text == "written through smb")
            .unwrap_or(false)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        std::fs::read_to_string(server.work.join("sub/written.txt")).unwrap(),
        "written through smb"
    );
    let written = backend.query(&fresh, AttrSet::BASIC, &cx).await.unwrap();
    assert_eq!(written.kind, EntryKind::File);
    assert_eq!(written.size, Some(19));

    backend
        .mutate(
            MutateOp::Delete {
                path: renamed.clone(),
            },
            &cx,
        )
        .await
        .unwrap();
    backend
        .mutate(MutateOp::Delete { path: made }, &cx)
        .await
        .unwrap();
    assert!(!server.work.join("renamed.txt").exists());

    // 6) 复制/移动：移动是服务端 rename，复制是 worker 读+写
    let source = root.join("sub").unwrap().join("written.txt").unwrap();
    let copy = root.join("copied.txt").unwrap();
    let plan = mojia_vfs_proto::TransferPlan {
        items: vec![mojia_vfs_proto::TransferItem {
            from: mojia_vfs_proto::Location::new(
                mojia_vfs_proto::MountId::from_raw(1),
                source.clone(),
            ),
            to: mojia_vfs_proto::Location::new(mojia_vfs_proto::MountId::from_raw(1), copy.clone()),
        }],
        mode: mojia_vfs_proto::TransferMode::Copy,
        on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
    };
    let mut sink2 = Collect::default();
    let report = backend.transfer(&plan, &mut sink2, &cx).await.unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert_eq!(
        std::fs::read_to_string(server.work.join("copied.txt")).unwrap(),
        "written through smb"
    );

    // 复制到已存在的名字 + Rename 策略 → 落成 copied (1).txt
    let plan = mojia_vfs_proto::TransferPlan {
        items: vec![mojia_vfs_proto::TransferItem {
            from: mojia_vfs_proto::Location::new(
                mojia_vfs_proto::MountId::from_raw(1),
                source.clone(),
            ),
            to: mojia_vfs_proto::Location::new(mojia_vfs_proto::MountId::from_raw(1), copy.clone()),
        }],
        mode: mojia_vfs_proto::TransferMode::Copy,
        on_conflict: mojia_vfs_proto::ConflictPolicy::Rename,
    };
    let mut sink3 = Collect::default();
    let report = backend.transfer(&plan, &mut sink3, &cx).await.unwrap();
    match &report.items[0] {
        mojia_vfs_proto::TransferOutcome::Done { to, .. } => {
            assert_eq!(to.path.name(), Some("copied (1).txt"))
        }
        other => panic!("期望 Done，得到 {other:?}"),
    }

    // 移动：源消失
    let moved = root.join("moved.txt").unwrap();
    let plan = mojia_vfs_proto::TransferPlan {
        items: vec![mojia_vfs_proto::TransferItem {
            from: mojia_vfs_proto::Location::new(
                mojia_vfs_proto::MountId::from_raw(1),
                copy.clone(),
            ),
            to: mojia_vfs_proto::Location::new(mojia_vfs_proto::MountId::from_raw(1), moved),
        }],
        mode: mojia_vfs_proto::TransferMode::Move,
        on_conflict: mojia_vfs_proto::ConflictPolicy::Skip,
    };
    let mut sink4 = Collect::default();
    let report = backend.transfer(&plan, &mut sink4, &cx).await.unwrap();
    assert!(report.is_all_ok(), "{report:?}");
    assert!(!server.work.join("copied.txt").exists());
    assert!(server.work.join("moved.txt").exists());

    // 6b) 复制/移动都是服务端语义：字节不经过我们（三个后端里只有 SMB 两条都成立）
    assert!(backend.caps().transfer.server_side_copy);
    assert!(backend.caps().transfer.server_side_move);

    // 7) CHANGE_NOTIFY：服务器侧新建文件 → watch 里出现带身份的 Created
    let (tx, rx) = mpsc::channel();
    backend
        .watch(&root, false, Arc::new(ChannelEvents(tx)), &cx)
        .await
        .unwrap();
    // 第一次 CHANGE_NOTIFY 到了 smbd，它才开始看 inotify：写之前等一下
    tokio::time::sleep(Duration::from_millis(700)).await;
    std::fs::write(server.work.join("watched.txt"), b"x").unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let (id, path) = loop {
        assert!(Instant::now() < deadline, "10 秒内该收到 CHANGE_NOTIFY");
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(mojia_vfs_proto::Event::Created { id, path })
            | Ok(mojia_vfs_proto::Event::Changed { id, path }) => break (id, path),
            Ok(mojia_vfs_proto::Event::Invalid) => panic!("watch 断了，不该是 Invalid"),
            _ => continue,
        }
    };
    assert_eq!(path.name(), Some("watched.txt"));
    // 事件里的 id 与 query 同源（有 index_number 时就是服务器给的）
    let info = backend
        .query(&root.join("watched.txt").unwrap(), AttrSet::BASIC, &cx)
        .await
        .unwrap();
    assert_eq!(id, info.id, "CHANGE_NOTIFY 的 id 必须与 query 一致");

    // 8) 回收站：明确不支持
    assert_eq!(
        backend
            .mutate(
                MutateOp::Trash {
                    paths: vec![root.join("sub").unwrap()],
                },
                &cx,
            )
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotSupported
    );
}

struct ChannelEvents(mpsc::Sender<mojia_vfs_proto::Event>);

impl mojia_vfs_backend::EventSink for ChannelEvents {
    fn send(&self, event: mojia_vfs_proto::Event) {
        // 接收端只在测试里，挂了就挂了
        let _ = self.0.send(event);
    }
}

#[derive(Default)]
struct Collect {
    rows: Vec<mojia_vfs_proto::FileInfo>,
}

impl Sink for Collect {
    fn rows(&mut self, rows: Vec<mojia_vfs_proto::FileInfo>) {
        self.rows.extend(rows);
    }
    fn progress(&mut self, _progress: mojia_vfs_proto::Progress) {}
    fn done(&mut self, _summary: mojia_vfs_proto::Summary) {}
    fn fail(&mut self, _error: mojia_vfs_proto::Error) {}
}
