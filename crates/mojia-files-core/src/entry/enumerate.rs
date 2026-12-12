//! 文件夹枚举：**阻塞读取线程 + 分批投递**，主循环只收做好的行。
//!
//! 为什么不用"在主循环里 await"：`FileInfo → Entry`（字符串分配、MIME 兜底、类型文案、
//! 排序键）全部是 CPU 活。参考工程实测 10 万文件要吃掉约 0.5 s 的主循环时间。
//! 这里把整行构建搬进读取线程（`docs/20` §4.3：线程转换不在主循环）。
//!
//! 分批（照 `openxplorer` 的实测值）：
//!
//! - 首批 [`FIRST_BATCH`] 行立即投递 —— 大目录的顶部马上能看见；
//! - 之后每批 [`LATER_BATCH`] 行；
//! - 调用方可以自己再合并批次（文档里的 250 ms 窗口），本模块只保证批次大小。
//!
//! 取消：`Listing` 被 drop 时置取消标志并丢掉 VFS 的 `Listing`（它的 Drop 会发
//! `Cancel` 帧），读取线程随即退出——不会泄漏，也不会把行塞进新列表。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use mojia_vfs::{AttrSet, ListingEvent, MountSpec, VfsPath, WaitError};

use super::{entry_from_info, Entry};
use crate::fs;

/// 首批的行数。
pub const FIRST_BATCH: usize = 64;
/// 之后每批的行数。
pub const LATER_BATCH: usize = 512;

/// 读取线程发回来的一件事。
#[derive(Debug)]
pub enum Read {
    /// 一批已经做好的行。
    Rows(Vec<Entry>),
    /// 整个文件夹读完了。
    End,
    /// 读失败（前面已经投递的行仍然有效）。
    Failed(EntryError),
}

/// 枚举失败的大类（给界面挑文案与是否提示挂载）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryErrorKind {
    /// 不存在。
    Missing,
    /// 没挂载（远端位置要先挂载）。
    NotMounted,
    /// 没权限。
    PermissionDenied,
    /// 其余。
    Other,
}

/// 枚举失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct EntryError {
    /// 大类。
    pub kind: EntryErrorKind,
    /// 原始错误文字。
    pub message: String,
}

impl EntryError {
    fn other(message: impl Into<String>) -> Self {
        Self {
            kind: EntryErrorKind::Other,
            message: message.into(),
        }
    }
}

/// 一次文件夹枚举。
///
/// `Listing` 是句柄：drop 它就取消枚举。短目录可能在你第一次 `recv` 之前就已经
/// 把行全部排进通道（无界通道，不会阻塞读取线程）。
pub struct Listing {
    uri: String,
    receiver: async_channel::Receiver<Read>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Listing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listing").field("uri", &self.uri).finish()
    }
}

impl Listing {
    /// 开始读 `uri`。
    ///
    /// # Errors
    ///
    /// 打开文件夹就失败时（不存在/没权限）直接返回，不建线程。
    pub fn start(uri: &str) -> Result<Self, EntryError> {
        // 回收站**自己列**本机 Trash 目录，不用 `trash:///`（那是 gvfsd-trash，
        // 读的是会话的 XDG 目录：沙箱/改过 XDG_DATA_HOME 的进程会看到错的回收站，
        // 而且和我们的写入路径对不上）。见 docs/20 §16.6。
        if uri.starts_with("trash:") {
            return Self::start_local_trash();
        }

        let fs = fs::shared()?;
        // 先建立枚举：这样"目录不存在/不是目录/没权限"能立刻反馈给调用方，
        // 而不是变成一条异步错误。
        let (mounted, path) = fs.mounted(uri)?;
        let spec = mounted.spec().clone();
        // 先同步问一次：不存在/不是目录/没权限要**立刻**告诉调用方，
        // 不能变成"枚举开始之后才来的一条异步错误"（界面已经切到新目录了）。
        mounted
            .query(&path, mojia_vfs::AttrSet::KIND)
            .map_err(fs::map_error)?;
        let listing = mounted
            .listing(&path, AttrSet::BASIC)
            .map_err(fs::map_error)?;

        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = async_channel::unbounded();
        let thread_cancel = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("mojia-files-listing".to_string())
            .spawn(move || read_folder(spec, path, listing, &thread_cancel, &sender))
            .map_err(|error| EntryError::other(error.to_string()))?;

        Ok(Self {
            uri: uri.to_string(),
            receiver,
            cancel,
            thread: Some(thread),
        })
    }

    /// 列本机回收站（`$XDG_DATA_HOME/Trash/files`）。
    fn start_local_trash() -> Result<Self, EntryError> {
        let trash = glib::user_data_dir().join("Trash");
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = async_channel::unbounded();
        let thread_cancel = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("mojia-files-trash".to_string())
            .spawn(move || read_local_trash(&trash, &thread_cancel, &sender))
            .map_err(|error| EntryError::other(error.to_string()))?;
        Ok(Self {
            uri: "trash:///".to_string(),
            receiver,
            cancel,
            thread: Some(thread),
        })
    }

    /// 正在读哪个地址。
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// 等下一条消息；通道关闭（读取线程退出）时返回 `None`。
    pub async fn recv(&self) -> Option<Read> {
        self.receiver.recv().await.ok()
    }

    /// 一份可以搬进 `async` 任务的接收端。
    pub fn handle(&self) -> ListingHandle {
        ListingHandle {
            receiver: self.receiver.clone(),
        }
    }

    /// 试着不等待地取走当前已经排队的消息（调用方用来合并批次）。
    pub fn try_drain(&self) -> Vec<Read> {
        let mut items = Vec::new();
        while let Ok(read) = self.receiver.try_recv() {
            items.push(read);
        }
        items
    }

    /// 主动取消（等同于 drop）。
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.receiver.close();
    }
}

/// [`Listing`] 的接收端：可以克隆、可以搬进 future。
#[derive(Debug, Clone)]
pub struct ListingHandle {
    receiver: async_channel::Receiver<Read>,
}

impl ListingHandle {
    /// 等下一条消息；通道关闭时返回 `None`。
    pub async fn recv(&self) -> Option<Read> {
        self.receiver.recv().await.ok()
    }

    /// 不等待地取走当前排队的全部消息。
    pub fn try_drain(&self) -> Vec<Read> {
        let mut items = Vec::new();
        while let Ok(read) = self.receiver.try_recv() {
            items.push(read);
        }
        items
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.receiver.close();
        if let Some(thread) = self.thread.take() {
            // 读取线程在 250 ms 内看到取消标志退出；等它结束，避免
            // "切目录之后旧线程还在往通道里塞行"。
            let _ = thread.join();
        }
    }
}

/// 在一个临时主循环里跑完一个 future（测试与"同步调 async"的入口用）。
///
/// 生产路径**不用它**：枚举/搜索/传输都是"线程 + 通道"，主循环只消费事件。
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let context = glib::MainContext::new();
    context.block_on(future)
}

/// 把一个目录**一次读完**（测试与小目录用；大目录请用 [`Listing`]）。
pub fn read_all(uri: &str) -> Result<Vec<Entry>, EntryError> {
    let listing = Listing::start(uri)?;
    let mut rows = Vec::new();
    loop {
        match listing.receiver.recv_blocking() {
            Ok(Read::Rows(batch)) => rows.extend(batch),
            Ok(Read::End) => return Ok(rows),
            Ok(Read::Failed(error)) => return Err(error),
            Err(_) => {
                return Err(EntryError {
                    kind: EntryErrorKind::NotMounted,
                    message: "枚举中途断开".to_string(),
                })
            }
        }
    }
}

/// 读取线程：把 VFS 的批次转成 [`Entry`] 并按大小投递。
fn read_folder(
    spec: MountSpec,
    path: VfsPath,
    mut listing: mojia_vfs::Listing,
    cancel: &AtomicBool,
    sender: &async_channel::Sender<Read>,
) {
    let mut batch: Vec<Entry> = Vec::with_capacity(FIRST_BATCH);
    let mut target = FIRST_BATCH;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match listing.recv_timeout(Duration::from_millis(250)) {
            Ok(ListingEvent::Rows(rows)) => {
                for info in rows {
                    let uri = match path.join(&info.name) {
                        Ok(child) => fs::uri_of(&spec, &child),
                        // 名字不合法（含 `/` 之类）：跳过，不让一条坏行毁掉整次枚举
                        Err(_) => continue,
                    };
                    batch.push(entry_from_info(uri, &info));
                }
                if batch.len() >= target {
                    let full = std::mem::replace(&mut batch, Vec::with_capacity(LATER_BATCH));
                    if sender.send_blocking(Read::Rows(full)).is_err() {
                        return;
                    }
                    target = LATER_BATCH;
                }
            }
            Ok(ListingEvent::Progress(_)) => {}
            Ok(ListingEvent::End(_)) => {
                if !batch.is_empty() {
                    let _ = sender.send_blocking(Read::Rows(batch));
                }
                let _ = sender.send_blocking(Read::End);
                return;
            }
            Ok(ListingEvent::Failed(error)) => {
                if !batch.is_empty() {
                    let _ = sender.send_blocking(Read::Rows(batch));
                }
                let _ = sender.send_blocking(Read::Failed(fs::map_error(error)));
                return;
            }
            Err(WaitError::Timeout) => continue,
            Err(WaitError::Closed) => {
                let _ = sender.send_blocking(Read::Failed(EntryError {
                    kind: EntryErrorKind::NotMounted,
                    message: "枚举中途断开".to_string(),
                }));
                return;
            }
        }
    }
}

/// 读本机回收站：`Trash/files/<name>` + `Trash/info/<name>.trashinfo`。
fn read_local_trash(
    trash: &std::path::Path,
    cancel: &AtomicBool,
    sender: &async_channel::Sender<Read>,
) {
    let files = trash.join("files");
    let entries = match std::fs::read_dir(&files) {
        Ok(entries) => entries,
        // 回收站还没建出来 = 空的，不是错误。
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let _ = sender.send_blocking(Read::End);
            return;
        }
        Err(error) => {
            let _ = sender.send_blocking(Read::Failed(EntryError::other(error.to_string())));
            return;
        }
    };
    let mut rows: Vec<Entry> = Vec::new();
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(row) = trash_entry(&files.join(&name), &name, trash) {
            rows.push(row);
        }
        if rows.len() >= LATER_BATCH {
            let full = std::mem::replace(&mut rows, Vec::with_capacity(LATER_BATCH));
            if sender.send_blocking(Read::Rows(full)).is_err() {
                return;
            }
        }
    }
    if !rows.is_empty() {
        let _ = sender.send_blocking(Read::Rows(rows));
    }
    let _ = sender.send_blocking(Read::End);
}

/// 一条回收站条目：数据文件 + `.trashinfo` 里的原始路径与删除时间。
fn trash_entry(
    data: &std::path::Path,
    trash_name: &str,
    trash_root: &std::path::Path,
) -> Option<Entry> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::symlink_metadata(data).ok()?;
    let uri = glib::filename_to_uri(data, None::<&str>)
        .ok()
        .map(|u| u.to_string())?;
    let mut entry = Entry {
        id: mojia_vfs::FileId::from_dev_ino(md.dev(), md.ino()),
        uri,
        name: trash_name.to_string(),
        sort_key: trash_name.into(),
        kind: super::EntryKind::File,
        size: Some(md.size()),
        modified: Some(md.mtime()),
        content_type: None,
        type_label: "文件".to_string(),
        icon_names: Vec::new(),
        is_hidden: false,
        is_symlink: false,
        // 回收站里的条目：可以还原（=重命名）、可以彻底删除
        can_rename: Some(true),
        can_trash: Some(false),
        can_delete: Some(true),
        can_write: Some(false),
        trash_orig_path: None,
        trash_deletion_date: None,
    };
    // 显示原名（与 Nautilus 一致），排序也按原名。
    let (original_path, deletion_date) = read_trashinfo(trash_root, trash_name);
    if let Some(original_path) = &original_path {
        if let Some(name) = std::path::Path::new(original_path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        {
            entry.sort_key = name.as_str().into();
            entry.name = name;
        }
    }
    entry.trash_orig_path = original_path;
    entry.trash_deletion_date = deletion_date;
    Some(entry)
}

/// 读 `.trashinfo`：`Path=` 是 percent-encoded 的。
fn read_trashinfo(trash_root: &std::path::Path, trash_name: &str) -> (Option<String>, Option<i64>) {
    let info_path = trash_root
        .join("info")
        .join(format!("{trash_name}.trashinfo"));
    let Ok(text) = std::fs::read_to_string(info_path) else {
        return (None, None);
    };
    let mut path = None;
    let mut date = None;
    for line in text.lines() {
        if let Some(recorded) = line.strip_prefix("Path=") {
            let decoded = glib::uri_unescape_string(recorded, None::<&str>)
                .map(|value| value.to_string())
                .unwrap_or_else(|| recorded.to_string());
            path = Some(decoded);
        } else if let Some(recorded) = line.strip_prefix("DeletionDate=") {
            date = glib::DateTime::from_iso8601(recorded, Some(&glib::TimeZone::local()))
                .ok()
                .map(|when| when.to_unix());
        }
    }
    (path, date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::sync::OnceLock;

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

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let uniq = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mojia-enumerate-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn uri_of(dir: &std::path::Path) -> String {
        glib::filename_to_uri(dir, None::<&str>)
            .unwrap()
            .to_string()
    }

    fn drain(listing: &Listing) -> (Vec<Entry>, Option<EntryError>) {
        let mut rows = Vec::new();
        let mut failed = None;
        loop {
            match futures_lite_block(listing) {
                Read::Rows(batch) => rows.extend(batch),
                Read::End => break,
                Read::Failed(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        (rows, failed)
    }

    /// 测试里同步等通道（生产代码是 async，这里只要结果）。
    fn futures_lite_block(listing: &Listing) -> Read {
        loop {
            if let Ok(read) = listing.receiver.try_recv() {
                return read;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn lists_files_and_folders_with_ids() {
        ensure_binaries();
        let dir = temp_dir("basic");
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();

        let listing = Listing::start(&uri_of(&dir)).unwrap();
        let (rows, failed) = drain(&listing);
        assert!(failed.is_none(), "{failed:?}");
        let mut names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "sub"]);
        let sub = rows.iter().find(|r| r.name == "sub").unwrap();
        assert_eq!(sub.kind, EntryKind::Directory);
        assert!(sub.is_dir());
        // 身份来自 VFS，不是 URI
        assert_ne!(rows[0].id, rows[1].id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_folder_fails_immediately() {
        ensure_binaries();
        let dir = temp_dir("missing");
        let missing = dir.join("nope");
        let err = Listing::start(&uri_of(&missing)).expect_err("该报错");
        assert_eq!(err.kind, EntryErrorKind::Missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_the_thread() {
        ensure_binaries();
        let dir = temp_dir("cancel");
        for i in 0..500 {
            std::fs::write(dir.join(format!("f{i:03}")), b"").unwrap();
        }
        let listing = Listing::start(&uri_of(&dir)).unwrap();
        listing.cancel();
        drop(listing); // 不该卡住
        let _ = std::fs::remove_dir_all(&dir);
    }
}
