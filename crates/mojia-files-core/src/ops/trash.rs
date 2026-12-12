//! 回收站：移入、还原、清空。
//!
//! **两条路径，别混用**（这是实测出来的关键事实）：
//!
//! | 动作 | 走哪条路 | 为什么 |
//! |---|---|---|
//! | 移入回收站 | VFS 的 `trash` | 进程内实现，会按文件所在卷挑 trash 目录（同卷用家目录的 `$XDG_DATA_HOME/Trash`）|
//! | 撤销"移到回收站"、清空回收站 | **直接读写本机 Trash 目录**（`Trash/files` + `Trash/info/*.trashinfo`）| 不需要 gvfs 守护进程；测试里把 `XDG_DATA_HOME` 指到临时目录就完全隔离 |
//! | 回收站视图里的"还原" | `gio` 从 `trash:///…` 移回 | 视图本来就是 gvfs 的 trash 后端列出来的，用同一套 |
//!
//! 为什么不能一律用 `trash:///`：那个 URI 由 **gvfsd-trash 守护进程**实现，它读的是
//! *会话* 的 XDG 目录，测试进程里改 `XDG_DATA_HOME` 对守护进程无效 —— 于是
//! "枚举回收站"既看不到刚删的东西，也可能动到真实用户的回收站。所以凡是
//! **可撤销/可清空**的动作，都落在本机目录上。
//!
//! 三条硬规则：
//!
//! 1. **绝不降级**：`trash()` 失败就记进 `failed`，不碰 `delete()`；
//! 2. 还原时**原路上级不存在就先建**；同名被占用则取 `name (1).ext`；
//! 3. 不支持回收站的卷（FAT 等）返回 [`crate::ops::OpErrorKind::TrashUnsupported`]，
//!    由界面去问用户"要不要永久删除"。

use std::path::{Path, PathBuf};

use super::error::{OpError, OpErrorKind};
use super::guard::assert_removable;
use super::names::next_free_name;

/// 一条已移入回收站的记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    /// 移入前的 URI。
    pub original_uri: String,
    /// 移入前的绝对路径（用于还原）。
    pub original_path: String,
    /// 删除时间（Unix 秒）。
    pub deletion_date: i64,
}

/// 一次批量回收站操作的结果。
#[derive(Debug, Clone, Default)]
pub struct TrashReport {
    /// 成功的条目。
    pub trashed: Vec<Trashed>,
    /// 失败的条目（URI + 原因）。
    pub failed: Vec<(String, OpError)>,
}

impl TrashReport {
    /// 全失败？
    pub fn all_failed(&self) -> bool {
        self.trashed.is_empty() && !self.failed.is_empty()
    }

    /// 给状态栏的一句话。
    pub fn summary(&self) -> String {
        match (self.trashed.len(), self.failed.len()) {
            (ok, 0) => format!("已移到回收站：{ok} 项"),
            (0, failed) => format!("移到回收站失败：{failed} 项（{}）", self.first_error()),
            (ok, failed) => {
                format!(
                    "已移到回收站 {ok} 项，{failed} 项失败（{}）",
                    self.first_error()
                )
            }
        }
    }

    fn first_error(&self) -> String {
        self.failed
            .first()
            .map(|(_, error)| error.message.clone())
            .unwrap_or_default()
    }
}

/// 把一批 URI 移进回收站（阻塞版）。
pub fn trash_items_now(uris: &[String]) -> TrashReport {
    let mut report = TrashReport::default();
    for uri in uris {
        match trash_one(uri) {
            Ok(trashed) => report.trashed.push(trashed),
            Err(error) => report.failed.push((uri.clone(), error)),
        }
    }
    report
}

/// [`trash_items_now`] 的异步版。
pub async fn trash_items(uris: Vec<String>) -> TrashReport {
    super::run_blocking(move || Ok(trash_items_now(&uris)))
        .await
        .unwrap_or_else(|error| TrashReport {
            trashed: Vec::new(),
            failed: vec![(String::new(), error)],
        })
}

fn trash_one(uri: &str) -> Result<Trashed, OpError> {
    let path = assert_removable(uri)?;
    crate::fs::shared()
        .and_then(|fs| fs.trash(&[uri.to_string()]))
        .map_err(|error| {
            if error.kind == crate::entry::EntryErrorKind::Other
                && error.message.contains("NotSupported")
            {
                OpError::not_supported(error.message)
            } else {
                OpError::from_entry(error)
            }
        })?;
    Ok(Trashed {
        original_uri: uri.to_string(),
        original_path: path.display().to_string(),
        deletion_date: now(),
    })
}

/// 一次还原的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// 还原到的 URI（原路被占用时会是 `name (1).ext`）。
    pub to_uri: String,
}

/// 把回收站视图里的条目（`trash:///…`）还原到 `original_path`。
///
/// # Errors
///
/// 条目不存在、原路上级无法创建、目的地不可写。
pub fn restore_now(trash_uri: &str, original_path: &str) -> Result<Restored, OpError> {
    let destination = restore_destination(original_path)?;
    crate::fs::shared()
        .and_then(|fs| fs.rename(trash_uri, &destination))
        .map_err(OpError::from_entry)?;
    Ok(Restored {
        to_uri: destination,
    })
}

/// [`restore_now`] 的异步版。
pub async fn restore(trash_uri: String, original_path: String) -> Result<Restored, OpError> {
    super::run_blocking(move || restore_now(&trash_uri, &original_path)).await
}

/// 按原始路径把东西从**本机回收站目录**捞回来（撤销"移到回收站"用）。
///
/// 找不到条目时报错，不猜。
///
/// # Errors
///
/// 本机回收站里没有这个原始路径的条目；或还原过程失败。
pub fn restore_original_now(original_path: &str) -> Result<Restored, OpError> {
    let (data_file, info_file) = find_local_trash_item(original_path).ok_or_else(|| {
        OpError::new(
            OpErrorKind::NotFound,
            "回收站里找不到这个条目的记录（可能在别的卷上）",
        )
    })?;
    let destination = restore_destination(original_path)?;
    let data_uri = glib::filename_to_uri(&data_file, None::<&str>)
        .map(|uri| uri.to_string())
        .map_err(|_| OpError::new(OpErrorKind::Other, "拼不出回收站条目的地址"))?;
    crate::fs::shared()
        .and_then(|fs| fs.rename(&data_uri, &destination))
        .map_err(OpError::from_entry)?;
    // 数据回来了才删元数据；删不掉不算失败（只是一条残留的 .trashinfo）。
    let _ = std::fs::remove_file(info_file);
    Ok(Restored {
        to_uri: destination,
    })
}

/// 回收站有多大（设置中心的「隐私」面板要显示这个）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrashStats {
    /// 顶层条目数（一个目录算一条）
    pub items: usize,
    /// 总字节数（目录递归累加）
    pub bytes: u64,
}

/// 统计本机回收站。取不到目录就返回全零（= 空的，不报错）。
pub fn trash_stats_now() -> TrashStats {
    let Some(trash) = local_trash_dir() else {
        return TrashStats::default();
    };
    let files = trash.join("files");
    let Ok(entries) = std::fs::read_dir(&files) else {
        return TrashStats::default();
    };
    let mut stats = TrashStats::default();
    for entry in entries.flatten() {
        stats.items += 1;
        stats.bytes += size_of_path(&entry.path());
    }
    stats
}

/// 递归求大小（符号链接只算链接本身，不跟进去——否则可能绕到 `/`）。
fn size_of_path(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        total += size_of_path(&entry.path());
    }
    total
}

/// 清空本机回收站（`$XDG_DATA_HOME/Trash`）。
///
/// 为什么不用 `trash:///`：那要经过 gvfsd-trash，既看不到测试进程里的临时回收站，
/// 也可能清掉真实用户的东西。别的卷上的回收站（`/mnt/.Trash-1000`）留给 F5。
pub fn empty_trash_now() -> TrashReport {
    let mut report = TrashReport::default();
    let Some(trash) = local_trash_dir() else {
        report.failed.push((
            "trash".to_string(),
            OpError::new(OpErrorKind::Other, "取不到本机回收站目录"),
        ));
        return report;
    };
    let files = trash.join("files");
    let info = trash.join("info");
    let Ok(entries) = std::fs::read_dir(&files) else {
        return report; // 回收站还没建出来 = 空的
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let uri = glib::filename_to_uri(&path, None::<&str>)
            .map(|uri| uri.to_string())
            .unwrap_or_default();
        match super::delete::remove_tree_now(&uri) {
            Ok(()) => {
                let _ = std::fs::remove_file(
                    info.join(format!("{}.trashinfo", entry.file_name().to_string_lossy())),
                );
                report.trashed.push(Trashed {
                    original_uri: path.display().to_string(),
                    original_path: String::new(),
                    deletion_date: 0,
                });
            }
            Err(error) => report.failed.push((path.display().to_string(), error)),
        }
    }
    report
}

/// [`empty_trash_now`] 的异步版。
pub async fn empty_trash() -> TrashReport {
    super::run_blocking(move || Ok(empty_trash_now()))
        .await
        .unwrap_or_else(|error| TrashReport {
            trashed: Vec::new(),
            failed: vec![(String::new(), error)],
        })
}

/// 还原目的地：原路上级不存在就建，同名被占用就取 `name (1).ext`。
fn restore_destination(original_path: &str) -> Result<String, OpError> {
    let path = std::path::Path::new(original_path);
    let parent = path
        .parent()
        .ok_or_else(|| OpError::new(OpErrorKind::Refused, "原始位置没有上级目录"))?;
    let parent_uri = glib::filename_to_uri(parent, None::<&str>)
        .map(|uri| uri.to_string())
        .map_err(|_| OpError::new(OpErrorKind::Other, "拼不出原始位置的地址"))?;
    let fs = crate::fs::shared().map_err(OpError::from_entry)?;
    if !fs.is_dir(&parent_uri) {
        // 原路上级可能被删了：按"逐级建"的意思，直接建出来（本地路径才这么做）
        std::fs::create_dir_all(parent).map_err(|error| {
            OpError::from_entry(crate::entry::EntryError {
                kind: crate::entry::EntryErrorKind::Other,
                message: error.to_string(),
            })
        })?;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let free = next_free_name(&parent_uri, &name)?;
    crate::fs::join(&parent_uri, &free).map_err(OpError::from_entry)
}

/// 本机回收站目录（`$XDG_DATA_HOME/Trash`）。
fn local_trash_dir() -> Option<PathBuf> {
    let data = glib::user_data_dir();
    (!data.as_os_str().is_empty()).then(|| data.join("Trash"))
}

/// 按 `Path=` 在 `.trashinfo` 里找条目，返回（数据文件, 元数据文件）。
///
/// `Path=` 是 percent-encoded 的（freedesktop 规范），用 `g_uri_unescape_string` 解。
fn find_local_trash_item(original_path: &str) -> Option<(PathBuf, PathBuf)> {
    let trash = local_trash_dir()?;
    let info = trash.join("info");
    let files = trash.join("files");
    let entries = std::fs::read_dir(&info).ok()?;
    for entry in entries.flatten() {
        let info_file = entry.path();
        if info_file.extension().and_then(|ext| ext.to_str()) != Some("trashinfo") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&info_file) else {
            continue;
        };
        let Some(recorded) = text.lines().find_map(|line| line.strip_prefix("Path=")) else {
            continue;
        };
        let decoded = glib::uri_unescape_string(recorded, None::<&str>)
            .map(|value| value.to_string())
            .unwrap_or_else(|| recorded.to_string());
        if Path::new(&decoded) != Path::new(original_path) {
            continue;
        }
        let stem = info_file
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())?;
        return Some((files.join(stem), info_file));
    }
    None
}

fn now() -> i64 {
    glib::DateTime::now_local()
        .map(|now| now.to_unix())
        .unwrap_or_default()
}
