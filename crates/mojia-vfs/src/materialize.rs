//! `materialize`：把远程文件**落成本地路径**，并在回写时守住"绝不默默覆盖"。
//!
//! 这是"路径交付"的唯一入口（`docs/25` §C4）：viewer、web 下载、把文件交给自己
//! 不认识的外部程序，都走这里。它把一次编辑拆成三个时刻——
//!
//! ```text
//! 10:00  远端 a.jpg  ──materialize──▶  staging/<mount>-<hash>/a.jpg   基线记下
//! 10:05  用户在 GIMP 里改
//! 11:00  同事在服务器上换了新版本
//! 11:30  Ctrl+S → writeback  ← 两边都基于同一基线改过 = 冲突
//! ```
//!
//! `writeback` 的规则是写死的（`Caps.writeback` 决定能检测到什么）：
//!
//! - **绝不默默覆盖**：远端基线变了 → 默认落成 `a (冲突副本).jpg`，原文件不动；
//! - **判定不了就不自动回写**：`WritebackCaps::ManualOnly`/`None` 直接拒；
//! - **上传先写临时名再改名**，半途失败不会在远端留下半个文件。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mojia_vfs_proto::{
    AttrSet, Error, ErrorKind, FileInfo, OpenMode, Timestamp, VfsPath, WritebackCaps,
};

use crate::{Conn, Mounted};

/// 落成本地时记下的"两侧基线"。
///
/// 远端基线用 `(size, mtime)`——三个后端都拿得到（SMB 还能给 file id，但
/// `writeback` 判定用不着它）。本地基线同理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Baseline {
    size: Option<u64>,
    mtime: Option<Timestamp>,
}

impl Baseline {
    fn of(info: &FileInfo) -> Self {
        Self {
            size: info.size,
            mtime: info.mtime,
        }
    }

    fn of_local(path: &Path) -> Result<Self, Error> {
        let meta = std::fs::metadata(path)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        Ok(Self {
            size: Some(meta.len()),
            mtime: meta.modified().ok().map(Timestamp::from_system_time),
        })
    }

    /// 两侧都可能只给了其中一个字段：能比的就比，比不了就当"没变"。
    fn differs(&self, other: &Self) -> bool {
        match (self.size, other.size) {
            (Some(a), Some(b)) if a != b => return true,
            _ => {}
        }
        match (self.mtime, other.mtime) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        }
    }
}

/// `materialize` 的产物：本地路径 + 两侧基线。
///
/// 它不是一个"句柄"，没有任何资源要关——删掉本地文件也不影响远端。
#[derive(Clone)]
pub struct Materialized {
    conn: Arc<Conn>,
    remote: VfsPath,
    local: PathBuf,
    /// 远端在落盘那一刻的样子。
    remote_baseline: Baseline,
    /// 落盘那一刻本地副本的样子（用来判断"用户到底改没改"）。
    local_baseline: Baseline,
}

impl std::fmt::Debug for Materialized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Materialized")
            .field("remote", &self.remote)
            .field("local", &self.local)
            .finish()
    }
}

impl Materialized {
    /// 交付给外部程序的路径。
    pub fn local_path(&self) -> &Path {
        &self.local
    }

    /// 它对应哪个远端条目。
    pub fn remote_path(&self) -> &VfsPath {
        &self.remote
    }

    /// 本地副本被改过没有。UI 靠它把"有修改未上传"显示出来（硬规则③）。
    pub fn is_pending(&self) -> bool {
        match Baseline::of_local(&self.local) {
            Ok(now) => self.local_baseline.differs(&now),
            // 本地文件都没了：没得上传，也不算"待上传"
            Err(_) => false,
        }
    }
}

/// 回写策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritebackPolicy {
    /// 默认：远端变过就留冲突副本，原文件一个字节都不动。
    KeepCopy,
    /// 用户明确说了"覆盖"。仍然先写临时名再改名。
    Overwrite,
}

/// 回写结果。**每一种都如实说清楚发生了什么**。
#[derive(Debug)]
pub enum Writeback {
    /// 本地没改，什么都没做。
    Unchanged,
    /// 传上去了。
    Uploaded { bytes: u64 },
    /// 远端在我们编辑期间变过：原文件没动，另存了一份冲突副本。
    KeptCopy { copy: VfsPath, bytes: u64 },
}

impl Mounted {
    /// 把远程条目复制到 `staging` 下并返回本地路径（`docs/25` §C4）。
    ///
    /// 目录不支持：`materialize` 只交付**单文件**，要一棵树请用 FUSE 视图。
    pub fn materialize(&self, path: &VfsPath, staging: &Path) -> Result<Materialized, Error> {
        let info = self.conn.query(path, AttrSet::BASIC | AttrSet::MTIME)?;
        if info.kind != mojia_vfs_proto::EntryKind::File {
            return Err(Error::new(
                ErrorKind::NotSupported,
                "materialize 只交付单文件；目录请用 FUSE 视图",
            ));
        }

        // 每个远端条目一个目录：同名不同路径不会互相踩。
        let dir = staging.join(format!(
            "{}-{:016x}",
            self.conn.mount.raw(),
            path_hash(path)
        ));
        std::fs::create_dir_all(&dir)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let name = path.name().unwrap_or("file");
        let local = dir.join(name);

        // 先写临时名再改名：中途失败/取消不会留下一个"看起来完整"的副本。
        let temp = dir.join(format!(".{name}.mojia-part"));
        let mut file = self.open(path, OpenMode::READ)?;
        let mut out = std::fs::File::create(&temp)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buffer)
                .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
            if n == 0 {
                break;
            }
            out.write_all(&buffer[..n])
                .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        }
        out.flush()
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        drop(out);
        drop(file);
        std::fs::rename(&temp, &local)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;

        Ok(Materialized {
            conn: self.conn.clone(),
            remote: path.clone(),
            local_baseline: Baseline::of_local(&local)?,
            local,
            remote_baseline: Baseline::of(&info),
        })
    }

    /// 把本地副本传回远端（`docs/25` §C4 的三条硬规则）。
    ///
    /// 能力不够就不假装能：`Caps.writeback == None | ManualOnly` 直接拒，
    /// 让调用方走"另存为 + 手动上传"。
    pub fn writeback(
        &self,
        item: &Materialized,
        policy: WritebackPolicy,
    ) -> Result<Writeback, Error> {
        if item.conn.mount != self.conn.mount {
            return Err(Error::new(
                ErrorKind::Other,
                "这个副本不是这个挂载落下来的",
            ));
        }
        match self.conn.caps.writeback {
            WritebackCaps::DetectVersion => {}
            WritebackCaps::None | WritebackCaps::ManualOnly => {
                return Err(Error::new(
                    ErrorKind::NotSupported,
                    "这个后端判定不了远端是否变过（Caps.writeback），只能手动上传",
                ))
            }
        }

        // 本地没改就什么都不做——不要制造无意义的写入
        if !item.is_pending() {
            return Ok(Writeback::Unchanged);
        }
        // 远端在我们编辑期间变了？
        let remote_now = self
            .conn
            .query(&item.remote, AttrSet::BASIC | AttrSet::MTIME)?;
        let remote_changed = item.remote_baseline.differs(&Baseline::of(&remote_now));

        if remote_changed && policy == WritebackPolicy::KeepCopy {
            // 硬规则①：绝不默默覆盖。原文件不动，写一个冲突副本。
            let target = unique_name(self, &item.remote)?;
            let bytes = self.upload(item, &target)?;
            return Ok(Writeback::KeptCopy {
                copy: target,
                bytes,
            });
        }

        let bytes = self.upload(item, &item.remote)?;
        Ok(Writeback::Uploaded { bytes })
    }

    /// 上传：写临时名 → 改名。半途失败时远端原文件仍然完好。
    fn upload(&self, item: &Materialized, target: &VfsPath) -> Result<u64, Error> {
        let name = target.name().unwrap_or("file");
        let temp = target
            .parent()
            .unwrap_or_else(|| target.clone())
            .join(&format!(".{name}.mojia-part"))
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;

        let mut source = std::fs::File::open(&item.local)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        let mut remote = self.open(
            &temp,
            OpenMode::WRITE | OpenMode::CREATE | OpenMode::TRUNCATE,
        )?;
        let mut buffer = vec![0u8; 64 * 1024];
        let mut written: u64 = 0;
        let result = loop {
            let n = match source.read(&mut buffer) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(error) => break Err(Error::new(ErrorKind::Io, error.to_string())),
            };
            match remote.write_all(&buffer[..n]) {
                Ok(()) => written += n as u64,
                Err(error) => break Err(Error::new(ErrorKind::Io, error.to_string())),
            }
        };
        drop(remote);

        match result {
            Ok(()) => {
                // 目标已存在时 rename 会失败（SFTP v3 语义）；先删再改名
                if self.conn.query(target, AttrSet::BASIC).is_ok() {
                    let _ = self.delete(target);
                }
                self.rename(&temp, target)?;
                Ok(written)
            }
            Err(error) => {
                // 清掉自己造的半成品，别留给用户
                let _ = self.delete(&temp);
                Err(error)
            }
        }
    }
}

/// `a.jpg` → `a (冲突副本).jpg`
pub(crate) fn unique_name(mounted: &Mounted, path: &VfsPath) -> Result<VfsPath, Error> {
    let name = path.name().unwrap_or("file");
    let (stem, extension) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let parent = path.parent().unwrap_or_else(VfsPath::root);
    for n in 1..1000 {
        let candidate = if n == 1 {
            format!("{stem} (冲突副本){extension}")
        } else {
            format!("{stem} (冲突副本 {n}){extension}")
        };
        let candidate = parent
            .join(&candidate)
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;
        if mounted.query(&candidate, AttrSet::BASIC).is_err() {
            return Ok(candidate);
        }
    }
    Err(Error::new(
        ErrorKind::AlreadyExists,
        "冲突副本的名字都占满了",
    ))
}

fn path_hash(path: &VfsPath) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.as_str().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
