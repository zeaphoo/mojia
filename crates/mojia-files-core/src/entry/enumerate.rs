//! 文件夹枚举：**阻塞枚举器跑在读取线程上**，主循环只收做好的行。
//!
//! 为什么不用 `enumerate_children_async`：它的回调在主循环上，于是
//! `GFileInfo → Entry`（字符串分配、MIME 兜底、类型文案、排序键）全部落在界面线程 ——
//! 参考工程实测 10 万文件要吃掉约 0.5 s 的主循环时间。这里把整行构建搬进读取线程。
//!
//! 分批（照 `openxplorer` 的实测值）：
//!
//! - 首批 [`FIRST_BATCH`] 行立即投递 —— 大目录的顶部马上能看见；
//! - 之后每批 [`LATER_BATCH`] 行；
//! - 调用方可以自己再合并批次（文档里的 250 ms 窗口），本模块只保证批次大小。
//!
//! 取消：`Listing` 被 drop 时取消 `Cancellable` 并断开通道，读取线程在下一个
//! `next_file` 返回错误后退出（不会泄漏、不会写进新列表）。

use std::thread::JoinHandle;

use gio::prelude::*;

use super::{entry_from_info, Entry, ATTRIBUTES};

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
    /// 没挂载（`NotMounted`：远端位置要先挂载）。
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
    fn from_glib(error: &glib::Error) -> Self {
        let kind = if error.matches(gio::IOErrorEnum::NotFound) {
            EntryErrorKind::Missing
        } else if error.matches(gio::IOErrorEnum::NotMounted) {
            EntryErrorKind::NotMounted
        } else if error.matches(gio::IOErrorEnum::PermissionDenied) {
            EntryErrorKind::PermissionDenied
        } else {
            EntryErrorKind::Other
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }
}

/// 一次文件夹枚举。
///
/// `Listing` 是句柄：drop 它就取消枚举。短目录可能在你第一次 `recv` 之前就已经
/// 把行全部排进通道（无界通道，不会阻塞读取线程）。
#[derive(Debug)]
pub struct Listing {
    uri: String,
    receiver: async_channel::Receiver<Read>,
    cancellable: gio::Cancellable,
    thread: Option<JoinHandle<()>>,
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
        let file = gio::File::for_uri(uri);
        // 先同步 stat 一次：这样"目录不存在/不是目录/没权限"能立刻反馈给调用方，
        // 而不是变成一条异步错误。枚举器本身在读取线程里创建（它不是 Send）。
        file.query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| EntryError::from_glib(&error))?;

        let cancellable = gio::Cancellable::new();
        let (sender, receiver) = async_channel::unbounded();
        let thread_cancellable = cancellable.clone();
        let thread_uri = uri.to_string();
        let thread = std::thread::Builder::new()
            .name("mojia-files-listing".to_string())
            .spawn(move || read_folder(&thread_uri, &thread_cancellable, &sender))
            .map_err(|error| EntryError {
                kind: EntryErrorKind::Other,
                message: error.to_string(),
            })?;

        Ok(Self {
            uri: uri.to_string(),
            receiver,
            cancellable,
            thread: Some(thread),
        })
    }

    /// 列本机回收站（`$XDG_DATA_HOME/Trash/files`）。
    fn start_local_trash() -> Result<Self, EntryError> {
        let trash = glib::user_data_dir().join("Trash");
        let (sender, receiver) = async_channel::unbounded();
        let cancellable = gio::Cancellable::new();
        let thread_cancellable = cancellable.clone();
        let thread = std::thread::Builder::new()
            .name("mojia-files-trash".to_string())
            .spawn(move || read_local_trash(&trash, &thread_cancellable, &sender))
            .map_err(|error| EntryError {
                kind: EntryErrorKind::Other,
                message: error.to_string(),
            })?;
        Ok(Self {
            uri: "trash:///".to_string(),
            receiver,
            cancellable,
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
    ///
    /// 用法：`Listing` 自己留在状态里（drop 即取消），把这个 handle 移进
    /// `glib::spawn_future_local` 的 future —— 这样既不用跨 `await` 借状态，
    /// 也不会让旧枚举把行塞进新列表（配合调用方的 generation 校验）。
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
        self.cancellable.cancel();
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

    /// 不等待地取走当前排队的全部消息（调用方用来把多批合成一次插入）。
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
        self.cancellable.cancel();
        self.receiver.close();
        if let Some(thread) = self.thread.take() {
            // 读取线程在 next_file 里被取消后很快返回；等它退出，避免
            // "切目录之后旧线程还在往通道里塞行"。
            let _ = thread.join();
        }
    }
}

/// 读本机回收站：`Trash/files/<name>` + `Trash/info/<name>.trashinfo`。
fn read_local_trash(
    trash: &std::path::Path,
    cancellable: &gio::Cancellable,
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
            let _ = sender.send_blocking(Read::Failed(EntryError {
                kind: EntryErrorKind::Other,
                message: error.to_string(),
            }));
            return;
        }
    };
    let mut rows: Vec<Entry> = Vec::new();
    for entry in entries.flatten() {
        if cancellable.is_cancelled() {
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
    let file = gio::File::for_path(data);
    let info = file
        .query_info(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .ok()?;
    let mut entry = entry_from_info(&file, &info);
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

/// 读取线程的主循环：在这里创建枚举器（`gio::FileEnumerator` 不是 `Send`）。
fn read_folder(uri: &str, cancellable: &gio::Cancellable, sender: &async_channel::Sender<Read>) {
    let file = gio::File::for_uri(uri);
    let enumerator =
        match file.enumerate_children(ATTRIBUTES, gio::FileQueryInfoFlags::NONE, Some(cancellable))
        {
            Ok(enumerator) => enumerator,
            Err(error) => {
                if !cancellable.is_cancelled() {
                    let _ = sender.send_blocking(Read::Failed(EntryError::from_glib(&error)));
                }
                return;
            }
        };
    let mut batch_size = FIRST_BATCH;
    let mut rows: Vec<Entry> = Vec::with_capacity(batch_size);
    loop {
        match enumerator.next_file(Some(cancellable)) {
            Ok(Some(info)) => {
                let child = enumerator.child(&info);
                rows.push(entry_from_info(&child, &info));
                if rows.len() == batch_size {
                    batch_size = LATER_BATCH;
                    let full = std::mem::replace(&mut rows, Vec::with_capacity(batch_size));
                    if sender.send_blocking(Read::Rows(full)).is_err() {
                        return;
                    }
                }
            }
            Ok(None) => break,
            Err(error) => {
                if !cancellable.is_cancelled() {
                    let _ = sender.send_blocking(Read::Failed(EntryError::from_glib(&error)));
                }
                return;
            }
        }
    }
    if !rows.is_empty() {
        let _ = sender.send_blocking(Read::Rows(rows));
    }
    let _ = sender.send_blocking(Read::End);
    // 关闭枚举器只是释放资源，不改变已经读到的内容。
    let _ = enumerator.close(gio::Cancellable::NONE);
}

/// 用自建的主循环跑一个 future（core 的测试与无 GTK 的调用方用）。
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let context = glib::MainContext::new();
    context.block_on(future)
}

/// 把一次枚举读干，返回（行, 是否正常结束）。
///
/// 这是给测试和"不需要增量"的调用方准备的便利函数；UI 应当用 [`Listing::recv`]
/// 逐批更新，才有"首屏先出来"的效果。
pub fn read_all(uri: &str) -> Result<Vec<Entry>, EntryError> {
    let listing = Listing::start(uri)?;
    let mut rows = Vec::new();
    block_on(async {
        while let Some(read) = listing.recv().await {
            match read {
                Read::Rows(mut batch) => rows.append(&mut batch),
                Read::End => break,
                Read::Failed(error) => return Err(error),
            }
        }
        Ok(rows)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-files-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            fs::create_dir_all(&path).expect("建临时目录");
            Self(path)
        }

        fn uri(&self) -> String {
            gio::File::for_path(&self.0).uri().to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_a_folder_in_batches_and_ends() {
        let dir = TempDir::new("plain");
        for index in 0..FIRST_BATCH + 10 {
            fs::write(dir.0.join(format!("file-{index:03}.txt")), b"x").expect("写文件");
        }
        let rows = read_all(&dir.uri()).expect("枚举成功");
        assert_eq!(rows.len(), FIRST_BATCH + 10);
        assert!(rows.iter().all(|row| row.name.ends_with(".txt")));
        assert!(rows.iter().any(|row| row.name == "file-000.txt"));
    }

    #[test]
    fn first_batch_is_small_so_the_top_shows_quickly() {
        let dir = TempDir::new("batched");
        for index in 0..FIRST_BATCH + 5 {
            fs::write(dir.0.join(format!("f{index}")), b"x").expect("写文件");
        }
        let listing = Listing::start(&dir.uri()).expect("开始枚举");
        let first = block_on(async { listing.recv().await }).expect("有消息");
        match first {
            Read::Rows(rows) => assert_eq!(rows.len(), FIRST_BATCH),
            other => panic!("首批应当是行，实际 {other:?}"),
        }
    }

    #[test]
    fn missing_folder_fails_immediately() {
        let error = Listing::start("file:///nonexistent-mojia-files-dir").expect_err("应当失败");
        assert_eq!(error.kind, EntryErrorKind::Missing);
    }

    #[test]
    fn dropping_the_listing_cancels_the_reader() {
        let dir = TempDir::new("cancel");
        for index in 0..64 {
            fs::write(dir.0.join(format!("f{index}")), b"x").expect("写文件");
        }
        let listing = Listing::start(&dir.uri()).expect("开始枚举");
        drop(listing); // 不能 panic、不能挂住
    }

    #[test]
    fn hidden_entries_are_listed_with_the_flag() {
        let dir = TempDir::new("hidden");
        fs::write(dir.0.join(".hidden"), b"x").expect("写隐藏文件");
        fs::write(dir.0.join("visible"), b"x").expect("写文件");
        let rows = read_all(&dir.uri()).expect("枚举成功");
        let hidden = rows
            .iter()
            .find(|row| row.name == ".hidden")
            .expect("隐藏项也要列出来");
        assert!(hidden.is_hidden, "由视图过滤，而不是不读");
        let visible = rows
            .iter()
            .find(|row| row.name == "visible")
            .expect("普通项");
        assert!(!visible.is_hidden);
    }

    #[test]
    fn directories_and_sizes_are_classified() {
        let dir = TempDir::new("kinds");
        fs::create_dir(dir.0.join("sub")).expect("建子目录");
        fs::write(dir.0.join("note.txt"), b"hello").expect("写文件");
        let rows = read_all(&dir.uri()).expect("枚举成功");
        let sub = rows.iter().find(|row| row.name == "sub").expect("子目录");
        assert!(sub.is_dir());
        assert_eq!(sub.size, None);
        assert_eq!(sub.type_label, "文件夹");
        let note = rows
            .iter()
            .find(|row| row.name == "note.txt")
            .expect("文件");
        assert_eq!(note.size, Some(5));
        assert!(!note.type_label.is_empty());
    }
}
