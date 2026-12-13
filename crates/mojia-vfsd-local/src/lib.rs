//! 本地文件系统后端。
//!
//! 它和 `sftp` / `smb` **完全同等**：走同一个 `Backend` trait、同一个 worker 进程、
//! 同一条数据面。这正是 `docs/25` §4.2 那条"唯一形态"的兑现——如果本地是特例，
//! metadata / 监视 / 回收站就要各写两套，gvfs 就是这么长出来的。
//!
//! ## 这个后端的三个要点
//!
//! 1. **身份**：`FileId = (dev, ino)`。改名不变，硬链接指向同一个 id，
//!    bind mount 两侧因为 `dev` 不同而是不同 id——这三种情况都是对的。
//! 2. **句柄**：`open` 真的 `open(2)`，fd 直接交给客户端（`SCM_RIGHTS`），
//!    读写不经过 worker。`stat_handle` 用 `fstat`，**不再碰路径**。
//! 3. **事件**：inotify 给的是路径，所以这里维护一张"路径 → 身份"的缓存；
//!    删除事件用缓存里的 id，缓存里没有就发 `Invalid`（诚实的逃生门），
//!    而不是编一个 id 出来。
//!
//! ## 已知限制
//!
//! - **非 UTF-8 文件名**在 V1 不可见：`VfsPath` 是 UTF-8 字符串，而 Linux 文件名是
//!   字节串。这里选择**跳过**而不是 lossy 转换——lossy 会把两个不同的名字映射成
//!   同一个路径，然后对错误的文件执行操作。
//! - 复制不保留 mtime/ACL（`std::fs::copy` 只带权限位）；要保留得引 `filetime`。
//! - 递归复制是**同步阻塞**的（在 worker 的 async 任务里直接 `std::fs`）。
//!   大目录会占住一个 runtime 线程——`docs/25` §11 R8 的背压问题一起解决。

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use mojia_vfs_backend::{Backend, Ctx, EventSink, Opening};
use mojia_vfs_proto::{
    AttrSet, AuthCaps, Caps, EntryKind, Error, ErrorKind, Event, FileId, FileInfo, Handle, Limits,
    LinkCaps, Location, MountSpec, MutateOp, OpenMode, Perms, Progress, Rights, SeekCaps, Sink,
    Summary, Timestamp, TransferMode, TransferOutcome, TransferPlan, TransferReport, VfsPath,
    WatchCaps, WriteCaps,
};
use notify::Watcher;

/// 枚举的批量大小（`docs/20` §4.3：首批小、之后 512）。
const BATCH: usize = 512;

pub struct LocalBackend {
    spec: MountSpec,
    caps: Caps,
    inner: Arc<Inner>,
    /// 保持 watcher 活着；`None` 表示还没人订阅。
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    handles: Mutex<Handles>,
}

struct Inner {
    /// 路径 → 身份。删除事件没有东西可 stat，只能靠这张表。
    ids: Mutex<HashMap<PathBuf, FileId>>,
    watches: Mutex<Vec<WatchEntry>>,
    /// inotify 把 rename 拆成 From/To 两条，这里接住前半条。
    pending_rename: Mutex<Option<(PathBuf, FileId)>>,
}

struct WatchEntry {
    path: PathBuf,
    recursive: bool,
    events: Arc<dyn EventSink>,
}

#[derive(Default)]
struct Handles {
    next: u64,
    open: HashMap<u64, OwnedFd>,
}

impl LocalBackend {
    pub fn new() -> Self {
        Self {
            spec: MountSpec::local(),
            caps: Caps {
                write: WriteCaps::CREATE
                    | WriteCaps::RENAME
                    | WriteCaps::DELETE
                    | WriteCaps::TRASH
                    | WriteCaps::SYMLINK
                    | WriteCaps::ATOMIC_RENAME,
                seek: SeekCaps::Random,
                append: true,
                truncate: true,
                watch: WatchCaps::Ids,
                // 本地没有"服务端"：rename 是 O(1) 的元数据操作（算服务端移动），
                // copy 必然要读+写。
                transfer: mojia_vfs_proto::TransferCaps {
                    server_side_copy: false,
                    server_side_move: true,
                },
                // `materialize` 回写要判"远端变没变"：本地拿 size+mtime 就够
                writeback: mojia_vfs_proto::WritebackCaps::DetectVersion,
                links: LinkCaps::SYMLINK | LinkCaps::HARDLINK,
                limits: Limits {
                    max_name_len: 255,
                    max_path_len: 4096,
                    max_file_size: u64::MAX,
                },
                concurrency: 4,
                auth: AuthCaps::NONE,
            },
            inner: Arc::new(Inner {
                ids: Mutex::new(HashMap::new()),
                watches: Mutex::new(Vec::new()),
                pending_rename: Mutex::new(None),
            }),
            watcher: Mutex::new(None),
            handles: Mutex::new(Handles::default()),
        }
    }

    /// 把 `VfsPath` 变成真实的 OS 路径。
    ///
    /// `VfsPath` 已经保证绝对、无 `..`、无 NUL，所以这里不需要再做任何校验
    /// ——这是把校验放在类型里换来的好处。
    fn os(path: &VfsPath) -> PathBuf {
        PathBuf::from(path.as_str())
    }

    fn remember(&self, path: &Path, id: FileId) {
        self.inner
            .ids
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), id);
    }

    fn recall(&self, path: &Path) -> Option<FileId> {
        self.inner.ids.lock().unwrap().get(path).cloned()
    }
}

impl Default for LocalBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Backend for LocalBackend {
    fn spec(&self) -> &MountSpec {
        &self.spec
    }

    fn caps(&self) -> &Caps {
        &self.caps
    }

    async fn query(&self, path: &VfsPath, attrs: AttrSet, cx: &Ctx) -> Result<FileInfo, Error> {
        cx.check()?;
        let os = Self::os(path);
        // 不跟随符号链接：`query` 问的是"这个条目"，不是"它指向的东西"
        let md = fs::symlink_metadata(&os).map_err(|e| io_error(&os, &e))?;
        let name = path.name().unwrap_or("/");
        let info = info_from_meta(&md, name, attrs);
        self.remember(&os, info.id.clone());
        if attrs.contains(AttrSet::SYMLINK_TARGET) && info.kind == EntryKind::Symlink {
            if let Ok(target) = fs::read_link(&os) {
                let mut info = info;
                info.target = Some(target.to_string_lossy().into_owned());
                return Ok(info);
            }
        }
        Ok(info)
    }

    async fn enumerate(
        &self,
        path: &VfsPath,
        attrs: AttrSet,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<(), Error> {
        cx.check()?;
        let os = Self::os(path);
        let dir = fs::read_dir(&os).map_err(|e| io_error(&os, &e))?;
        // 父目录可写 → 条目可删可改名。每个目录查一次，不逐条查。
        let parent_writable = writable(&os);

        let mut batch: Vec<FileInfo> = Vec::with_capacity(BATCH);
        let mut total: u64 = 0;
        for entry in dir {
            if batch.len() >= BATCH {
                cx.check()?;
                sink.rows(std::mem::take(&mut batch));
                sink.progress(Progress {
                    done: total,
                    total: None,
                    current: None,
                });
            }
            cx.check()?;
            let entry = match entry {
                Ok(e) => e,
                // 枚举中途某个条目消失是常态，跳过而不是整次失败
                Err(_) => continue,
            };
            let name = match entry.file_name().to_str() {
                Some(n) => n.to_string(),
                // 非 UTF-8：V1 跳过（见模块文档）
                None => continue,
            };
            let md = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mut info = info_from_meta(&md, &name, attrs);
            if parent_writable && attrs.contains(AttrSet::PERMS) {
                info.perms |= Perms::DELETE | Perms::RENAME;
            }
            self.remember(&entry.path(), info.id.clone());
            total += 1;
            batch.push(info);
        }
        if !batch.is_empty() {
            sink.rows(batch);
        }
        sink.done(Summary {
            entries: total,
            bytes: 0,
        });
        Ok(())
    }

    async fn open(&self, path: &VfsPath, mode: OpenMode, cx: &Ctx) -> Result<Opening, Error> {
        cx.check()?;
        let os = Self::os(path);
        let mut opts = fs::OpenOptions::new();
        if mode.contains(OpenMode::READ) {
            opts.read(true);
        }
        if mode.contains(OpenMode::WRITE) && !mode.contains(OpenMode::APPEND) {
            opts.write(true);
        }
        if mode.contains(OpenMode::APPEND) {
            opts.append(true);
        }
        if mode.contains(OpenMode::CREATE) {
            opts.create(true);
        }
        if mode.contains(OpenMode::EXCLUSIVE) {
            opts.create_new(true);
        }
        if mode.contains(OpenMode::TRUNCATE) {
            // std 要求 truncate 必须同时可写，否则 open 直接 EINVAL
            opts.write(true);
            opts.truncate(true);
        }
        if !mode.contains(OpenMode::READ)
            && !mode.contains(OpenMode::WRITE)
            && !mode.contains(OpenMode::APPEND)
        {
            return Err(Error::new(ErrorKind::Other, "open 至少要 READ 或 WRITE"));
        }

        let file = opts.open(&os).map_err(|e| io_error(&os, &e))?;
        let md = file.metadata().map_err(|e| io_error(&os, &e))?;
        let info = info_from_meta(&md, path.name().unwrap_or("/"), AttrSet::BASIC);

        // 实际权限：本地能给的都给了（只读挂载由 vfsd 层挡，不在这里猜）
        let mut rights = Rights::empty();
        if mode.contains(OpenMode::READ) {
            rights |= Rights::READ;
        }
        if mode.contains(OpenMode::WRITE) || mode.contains(OpenMode::APPEND) {
            rights |= Rights::WRITE;
        }
        if mode.contains(OpenMode::APPEND) {
            rights |= Rights::APPEND;
        }
        if mode.contains(OpenMode::TRUNCATE) {
            rights |= Rights::TRUNCATE;
        }
        rights |= Rights::SEEK;

        let fd: OwnedFd = file.into();
        let handle = {
            let mut h = self.handles.lock().unwrap();
            h.next += 1;
            let id = h.next;
            // 后端留一份：客户端 close(fd) 不会通知我们，`stat_handle` 还要用
            h.open
                .insert(id, fd.try_clone().map_err(|e| io_error(&os, &e))?);
            id
        };
        self.remember(&os, info.id.clone());
        Ok(Opening::new(Handle::new(handle), rights, info, fd))
    }

    async fn stat_handle(
        &self,
        handle: Handle,
        _attrs: AttrSet,
        cx: &Ctx,
    ) -> Result<FileInfo, Error> {
        cx.check()?;
        let h = self.handles.lock().unwrap();
        let fd = h
            .open
            .get(&handle.raw())
            .ok_or_else(|| Error::new(ErrorKind::Io, "句柄已关闭"))?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } < 0 {
            return Err(Error::from_io(&io::Error::last_os_error()));
        }
        Ok(info_from_stat(&st, ""))
    }

    async fn close(&self, handle: Handle) {
        // 幂等：重复关闭不报错（客户端重连会重发）
        self.handles.lock().unwrap().open.remove(&handle.raw());
    }

    async fn mutate(&self, op: MutateOp, cx: &Ctx) -> Result<(), Error> {
        cx.check()?;
        match op {
            MutateOp::Mkdir { path } => {
                let os = Self::os(&path);
                fs::create_dir(&os).map_err(|e| io_error(&os, &e))?;
                if let Ok(md) = fs::symlink_metadata(&os) {
                    let info = info_from_meta(&md, path.name().unwrap_or(""), AttrSet::BASIC);
                    self.remember(&os, info.id);
                }
                Ok(())
            }
            MutateOp::Rename { from, to } => {
                let (a, b) = (Self::os(&from), Self::os(&to));
                cx.check()?;
                fs::rename(&a, &b).map_err(|e| io_error(&a, &e))?;
                // 身份不变，但缓存要跟着搬
                if let Some(id) = self.recall(&a) {
                    self.inner.ids.lock().unwrap().remove(&a);
                    self.remember(&b, id);
                }
                Ok(())
            }
            MutateOp::Delete { path } => {
                let os = Self::os(&path);
                cx.check()?;
                let md = fs::symlink_metadata(&os).map_err(|e| io_error(&os, &e))?;
                let r = if md.is_dir() {
                    // 只删空目录：递归删除是调用方的遍历，不是后端偷偷展开
                    fs::remove_dir(&os)
                } else {
                    fs::remove_file(&os)
                };
                r.map_err(|e| io_error(&os, &e))?;
                self.inner.ids.lock().unwrap().remove(&os);
                Ok(())
            }
            MutateOp::Trash { paths } => {
                // freedesktop 规范由 `trash` crate 实现（纯 Rust，不走 gio）
                let os: Vec<PathBuf> = paths.iter().map(Self::os).collect();
                for p in &os {
                    cx.check()?;
                    trash::delete(p).map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
                    self.inner.ids.lock().unwrap().remove(p);
                }
                Ok(())
            }
            MutateOp::Symlink { target, path } => {
                let os = Self::os(&path);
                std::os::unix::fs::symlink(&target, &os).map_err(|e| io_error(&os, &e))
            }
        }
    }

    async fn transfer(
        &self,
        plan: &TransferPlan,
        sink: &mut dyn Sink,
        cx: &Ctx,
    ) -> Result<TransferReport, Error> {
        // 后端没有"问用户"的能力：Ask 必须由客户端先展开成 Skip/Rename/Overwrite
        if plan.on_conflict == mojia_vfs_proto::ConflictPolicy::Ask {
            return Err(Error::new(
                ErrorKind::NotSupported,
                "ConflictPolicy::Ask 要客户端先展开成具体策略",
            ));
        }

        let total = plan.items.len() as u64;
        let mut bytes_done: u64 = 0;
        let mut report = TransferReport::default();
        for (i, item) in plan.items.iter().enumerate() {
            // 取消之后不再开始新条目；剩下的**如实**记成 Cancelled，
            // 而不是让调用方以为"整批都没做"
            if let Err(e) = cx.check() {
                report.items.push(TransferOutcome::Failed(e));
                continue;
            }

            let from = Self::os(&item.from.path);
            let to = Self::os(&item.to.path);
            sink.progress(Progress {
                done: i as u64,
                total: Some(total),
                current: Some(item.from.path.clone()),
            });

            let outcome = match resolve_target(&to, plan.on_conflict) {
                Ok(None) => TransferOutcome::Skipped,
                Ok(Some(target)) => {
                    let mut tick = |n: u64| {
                        bytes_done += n;
                        sink.progress(Progress {
                            done: bytes_done,
                            total: None,
                            current: Some(item.from.path.clone()),
                        });
                    };
                    let r = match plan.mode {
                        TransferMode::Move => move_path(&from, &target, cx, &mut tick),
                        TransferMode::Copy => copy_path(&from, &target, cx, &mut tick),
                    };
                    match r {
                        Ok(bytes) => {
                            // 身份跟着走：移动后旧路径的缓存要清掉，新路径记上新 id
                            if plan.mode == TransferMode::Move {
                                let id = self.recall(&from);
                                self.inner.ids.lock().unwrap().remove(&from);
                                if let Some(id) = id {
                                    self.remember(&target, id);
                                }
                            } else if let Ok(md) = fs::symlink_metadata(&target) {
                                self.remember(&target, FileId::from_dev_ino(md.dev(), md.ino()));
                            }
                            TransferOutcome::Done {
                                to: Location::new(
                                    item.to.mount,
                                    to_vfs_path(&target).unwrap_or_else(|| item.to.path.clone()),
                                ),
                                bytes,
                            }
                        }
                        Err(e) => TransferOutcome::Failed(e),
                    }
                }
                Err(e) => TransferOutcome::Failed(e),
            };
            report.items.push(outcome);
        }

        sink.progress(Progress {
            done: bytes_done,
            total: Some(bytes_done.max(1)),
            current: None,
        });
        Ok(report)
    }

    async fn watch(
        &self,
        path: &VfsPath,
        recursive: bool,
        events: Arc<dyn EventSink>,
        cx: &Ctx,
    ) -> Result<(), Error> {
        cx.check()?;
        let os = Self::os(path);
        if !os.exists() {
            return Err(io_error(&os, &io::Error::from(io::ErrorKind::NotFound)));
        }

        let mut guard = self.watcher.lock().unwrap();
        if guard.is_none() {
            *guard = Some(self.make_watcher()?);
        }
        let watcher = guard.as_mut().unwrap();
        let mode = if recursive {
            notify::RecursiveMode::Recursive
        } else {
            notify::RecursiveMode::NonRecursive
        };
        watcher
            .watch(&os, mode)
            .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        drop(guard);

        self.inner.watches.lock().unwrap().push(WatchEntry {
            path: os,
            recursive,
            events,
        });
        Ok(())
    }

    async fn unwatch(&self, path: &VfsPath) -> Result<(), Error> {
        let os = Self::os(path);
        self.inner.watches.lock().unwrap().retain(|w| w.path != os);
        if let Some(w) = self.watcher.lock().unwrap().as_mut() {
            // 还有别的订阅者指着同一个路径时不能真取消，简单起见只在没人订阅时取消
            if !self
                .inner
                .watches
                .lock()
                .unwrap()
                .iter()
                .any(|w| w.path == os)
            {
                let _ = w.unwatch(&os);
            }
        }
        Ok(())
    }
}

impl LocalBackend {
    fn make_watcher(&self) -> Result<notify::RecommendedWatcher, Error> {
        let inner = self.inner.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let event = match res {
                Ok(e) => e,
                // inotify 溢出：整目录失效，别编造增量
                Err(_) => {
                    inner.broadcast(Event::Invalid, None);
                    return;
                }
            };
            inner.map_notify(event);
        })
        .map_err(|e| Error::new(ErrorKind::Io, e.to_string()))?;
        Ok(watcher)
    }
}

impl Inner {
    fn broadcast(&self, event: Event, path: Option<&Path>) {
        let watches = self.watches.lock().unwrap();
        for w in watches.iter() {
            // 递归订阅才关心子路径；非递归只关心自己
            let hit = match path {
                None => true,
                Some(p) => {
                    if w.recursive {
                        p == w.path || p.starts_with(&w.path)
                    } else {
                        // 非递归订阅一个目录时，关心的是**它里面**的条目
                        p == w.path || p.parent() == Some(w.path.as_path())
                    }
                }
            };
            if hit {
                w.events.send(event.clone());
            }
        }
    }

    fn id_of(&self, path: &Path) -> Option<FileId> {
        // 先 stat（最准），失败再查缓存（删除事件只能靠缓存）
        if let Ok(md) = fs::symlink_metadata(path) {
            let id = FileId::from_dev_ino(md.dev(), md.ino());
            self.ids
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), id.clone());
            return Some(id);
        }
        self.ids.lock().unwrap().get(path).cloned()
    }

    fn map_notify(&self, event: notify::Event) {
        use notify::event::{EventKind, ModifyKind, RenameMode};
        let first = match event.paths.first() {
            Some(p) => p.clone(),
            None => return,
        };
        let vpath = match to_vfs_path(&first) {
            Some(p) => p,
            None => {
                // 非 UTF-8：V1 不可寻址，只能让上层重读
                self.broadcast(Event::Invalid, Some(&first));
                return;
            }
        };

        match event.kind {
            EventKind::Create(_) => {
                if let Some(id) = self.id_of(&first) {
                    self.broadcast(Event::Created { id, path: vpath }, Some(&first));
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                if let Some(id) = self.id_of(&first) {
                    *self.pending_rename.lock().unwrap() = Some((first.clone(), id));
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::To))
            | EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                let pending = self.pending_rename.lock().unwrap().take();
                let to_id = self.id_of(&first);
                match (pending, to_id) {
                    (Some((from_path, from_id)), Some(to)) => {
                        let from_v = to_vfs_path(&from_path).unwrap_or_else(|| vpath.clone());
                        self.broadcast(
                            Event::Renamed {
                                from: from_id,
                                from_path: from_v,
                                to: to.clone(),
                                to_path: vpath,
                            },
                            Some(&first),
                        );
                    }
                    // 只有 To：当成新建（From 那条丢了，不如说实话）
                    (None, Some(to)) => self.broadcast(
                        Event::Created {
                            id: to,
                            path: vpath,
                        },
                        Some(&first),
                    ),
                    _ => self.broadcast(Event::Invalid, Some(&first)),
                }
            }
            EventKind::Modify(_) => {
                if let Some(id) = self.id_of(&first) {
                    self.broadcast(Event::Changed { id, path: vpath }, Some(&first));
                }
            }
            EventKind::Remove(_) => {
                let id = self.recall(&first);
                self.ids.lock().unwrap().remove(&first);
                match id {
                    Some(id) => self.broadcast(Event::Deleted { id, path: vpath }, Some(&first)),
                    // 没见过这个路径就删了：宁可让上层重读
                    None => self.broadcast(Event::Invalid, Some(&first)),
                }
            }
            // Access / Any / Other：不产生 VFS 事件（打开文件不该刷新目录）
            _ => {}
        }
    }

    fn recall(&self, path: &Path) -> Option<FileId> {
        self.ids.lock().unwrap().get(path).cloned()
    }
}

fn to_vfs_path(p: &Path) -> Option<VfsPath> {
    let s = p.to_str()?;
    VfsPath::new(s).ok()
}

/// `io::Error` → 闭集，并带上路径（`message` 是给人看的详情）。
fn io_error(path: &Path, e: &io::Error) -> Error {
    let mut err = Error::from_io(e);
    err.message = format!("{}: {}", path.display(), e);
    err
}

fn writable(dir: &Path) -> bool {
    let c = match std::ffi::CString::new(dir.as_os_str().as_bytes()) {
        Ok(c) => c,
        Err(_) => return false,
    };
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

fn kind_from_mode(mode: u32) -> EntryKind {
    match mode & libc::S_IFMT {
        libc::S_IFDIR => EntryKind::Dir,
        libc::S_IFREG => EntryKind::File,
        libc::S_IFLNK => EntryKind::Symlink,
        _ => EntryKind::Other,
    }
}

fn perms_from_mode(mode: u32) -> Perms {
    let mut p = Perms::empty();
    // 粗略的"任意一类用户能读/写"——真正的判定在 open 时由内核做
    if mode & 0o444 != 0 {
        p |= Perms::READ;
    }
    if mode & 0o222 != 0 {
        p |= Perms::WRITE;
    }
    p
}

fn info_from_meta(md: &fs::Metadata, name: &str, attrs: AttrSet) -> FileInfo {
    FileInfo {
        id: FileId::from_dev_ino(md.dev(), md.ino()),
        name: name.to_string(),
        kind: kind_from_mode(md.mode()),
        size: attrs.contains(AttrSet::SIZE).then_some(md.size()),
        mtime: attrs
            .contains(AttrSet::MTIME)
            .then(|| Timestamp::new(md.mtime(), md.mtime_nsec().clamp(0, 999_999_999) as u32)),
        content_type: None,
        icon: None,
        perms: if attrs.contains(AttrSet::PERMS) {
            perms_from_mode(md.mode())
        } else {
            Perms::empty()
        },
        target: None,
        mode: attrs.contains(AttrSet::MODE).then(|| md.mode()),
        owner: if attrs.contains(AttrSet::OWNER) {
            user_name(md.uid())
        } else {
            None
        },
        group: if attrs.contains(AttrSet::OWNER) {
            group_name(md.gid())
        } else {
            None
        },
    }
}

fn info_from_stat(st: &libc::stat, name: &str) -> FileInfo {
    FileInfo {
        id: FileId::from_dev_ino(st.st_dev, st.st_ino),
        name: name.to_string(),
        kind: kind_from_mode(st.st_mode),
        size: Some(st.st_size as u64),
        mtime: Some(Timestamp::new(
            st.st_mtime,
            st.st_mtime_nsec.clamp(0, 999_999_999) as u32,
        )),
        content_type: None,
        icon: None,
        perms: perms_from_mode(st.st_mode),
        target: None,
        mode: Some(st.st_mode),
        owner: user_name(st.st_uid),
        group: group_name(st.st_gid),
    }
}

/// uid → 用户名（查不到就返回 `None`，不编数字）。
fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0u8; 1024];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    unsafe { cstr(pwd.pw_name) }
}

/// gid → 组名。
fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0u8; 1024];
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::group = std::ptr::null_mut();
    let rc = unsafe {
        libc::getgrgid_r(
            gid,
            &mut grp,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    unsafe { cstr(grp.gr_name) }
}

unsafe fn cstr(ptr: *const libc::c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    Some(std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned())
}

// ── 复制/移动 ──────────────────────────────────────────────────────────────
//
// 规则来自 `docs/20` §6.1 的 8 条：先写临时名再原子改名、失败清理临时文件、
// 逐条如实回报、全程可取消、符号链接不跟随。

/// 目标已存在时按策略决定：`None` = 跳过，`Some(路径)` = 写到哪儿。
fn resolve_target(
    dst: &Path,
    policy: mojia_vfs_proto::ConflictPolicy,
) -> Result<Option<PathBuf>, Error> {
    use mojia_vfs_proto::ConflictPolicy;
    let exists = fs::symlink_metadata(dst).is_ok();
    if !exists {
        return Ok(Some(dst.to_path_buf()));
    }
    match policy {
        ConflictPolicy::Skip => Ok(None),
        ConflictPolicy::Rename => Ok(Some(unique_name(dst))),
        ConflictPolicy::Overwrite => Ok(Some(dst.to_path_buf())),
        ConflictPolicy::Ask => Err(Error::new(ErrorKind::NotSupported, "Ask 不该走到后端")),
    }
}

/// `a.txt` → `a (1).txt` → `a (2).txt` …（保留扩展名，和文件管理器一致）。
fn unique_name(dst: &Path) -> PathBuf {
    let parent = dst.parent().unwrap_or(Path::new("/"));
    let stem = dst
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = dst
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..10_000 {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    parent.join(format!("{stem} (copy){ext}"))
}

fn remove_existing(dst: &Path) -> Result<(), Error> {
    let md = match fs::symlink_metadata(dst) {
        Ok(md) => md,
        Err(_) => return Ok(()),
    };
    let r = if md.is_dir() {
        fs::remove_dir_all(dst)
    } else {
        fs::remove_file(dst)
    };
    r.map_err(|e| io_error(dst, &e))
}

/// 复制（目录递归、符号链接原样复制）。返回写出的字节数。
fn copy_path(src: &Path, dst: &Path, cx: &Ctx, tick: &mut dyn FnMut(u64)) -> Result<u64, Error> {
    cx.check()?;
    let md = fs::symlink_metadata(src).map_err(|e| io_error(src, &e))?;

    // 符号链接：复制链接本身，**不跟随**（跟随会把目录树复制成另一棵树）
    if md.file_type().is_symlink() {
        let target = fs::read_link(src).map_err(|e| io_error(src, &e))?;
        remove_existing(dst)?;
        std::os::unix::fs::symlink(&target, dst).map_err(|e| io_error(dst, &e))?;
        return Ok(0);
    }

    if md.is_dir() {
        if let Ok(existing) = fs::symlink_metadata(dst) {
            if !existing.is_dir() {
                remove_existing(dst)?;
            }
        }
        fs::create_dir_all(dst).map_err(|e| io_error(dst, &e))?;
        let mut bytes = 0;
        let entries = fs::read_dir(src).map_err(|e| io_error(src, &e))?;
        for entry in entries {
            cx.check()?;
            let entry = entry.map_err(|e| io_error(src, &e))?;
            bytes += copy_path(&entry.path(), &dst.join(entry.file_name()), cx, tick)?;
        }
        return Ok(bytes);
    }

    copy_file_atomic(src, dst, cx, tick)
}

/// 先写临时名再原子改名：中途失败/取消都不会留下"写了一半的目标文件"。
fn copy_file_atomic(
    src: &Path,
    dst: &Path,
    cx: &Ctx,
    tick: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let tmp = dst.with_file_name(format!(
        ".{name}.mojia-tmp-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));

    let r = (|| -> Result<u64, Error> {
        // 分块复制：每个块之间检查取消。`fs::copy` 是一次不可中断的 syscall，
        // 取消只能等到它结束——那样"取消后不留半成品"就成了运气问题。
        let bytes = copy_in_chunks(src, &tmp, cx, tick)?;
        // 发布之前再查一次：取消可能刚好落在最后一个块之后
        cx.check()?;
        if let Ok(md) = fs::symlink_metadata(dst) {
            if md.is_dir() {
                remove_existing(dst)?;
            }
        }
        fs::rename(&tmp, dst).map_err(|e| io_error(dst, &e))?;
        Ok(bytes)
    })();

    if r.is_err() {
        // 失败或取消：临时文件必须清掉
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// 分块复制（256 KiB 一块），每块之间检查取消。
fn copy_in_chunks(
    src: &Path,
    dst: &Path,
    cx: &Ctx,
    tick: &mut dyn FnMut(u64),
) -> Result<u64, Error> {
    use std::io::{Read, Write};
    let mut input = fs::File::open(src).map_err(|e| io_error(src, &e))?;
    let mut output = fs::File::create(dst).map_err(|e| io_error(dst, &e))?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        cx.check()?;
        let read = input.read(&mut buffer).map_err(|e| io_error(src, &e))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|e| io_error(dst, &e))?;
        total += read as u64;
        tick(read as u64);
    }
    output.flush().map_err(|e| io_error(dst, &e))?;
    Ok(total)
}

/// 移动：同设备就是 `rename(2)`（O(1)），跨设备退化成"复制成功后再删源"。
fn move_path(src: &Path, dst: &Path, cx: &Ctx, tick: &mut dyn FnMut(u64)) -> Result<u64, Error> {
    cx.check()?;
    // 目标类型不一致时先清掉（目录盖文件、文件盖目录都不该发生）
    if let (Ok(s), Ok(d)) = (fs::symlink_metadata(src), fs::symlink_metadata(dst)) {
        if s.is_dir() != d.is_dir() {
            remove_existing(dst)?;
        }
    }
    match fs::rename(src, dst) {
        Ok(()) => Ok(0),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            let bytes = copy_path(src, dst, cx, tick)?;
            cx.check()?;
            // 复制成功之后才删源：宁可留副本，也不能两边都没有
            remove_existing(src)?;
            Ok(bytes)
        }
        Err(e) => Err(io_error(dst, &e)),
    }
}

#[cfg(test)]
mod tests;
