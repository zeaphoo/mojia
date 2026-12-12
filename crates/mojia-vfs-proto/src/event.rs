//! 变更事件。
//!
//! ## 事件必须带身份
//!
//! 只给名字的事件在"重命名 + 同时新建同名文件"时无法区分，于是 UI 只能整目录重读
//! （这就是 gvfs 监视逻辑最脏的部分）。所以 [`Event`] 的每个变体都带 [`FileId`]，
//! 能带就带；只能给名字的后端在 `Caps.watch` 里降级成 `Names`，由客户端按名字+快照对账。
//!
//! ## `Invalid` 是诚实的逃生门
//!
//! inotify 队列溢出、远端重连、无法定位到条目时，**宁可让 UI 整目录重读**，
//! 也不要编一条"看起来像增量"的事件——编出来的增量会让 UI 进入一个回不去的错误状态
//! （`docs/25` §3 C5）。

use serde::{Deserialize, Serialize};

use crate::id::FileId;
use crate::path::VfsPath;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Event {
    Created {
        id: FileId,
        path: VfsPath,
    },
    Changed {
        id: FileId,
        path: VfsPath,
    },
    /// 改名/移动。**新旧 id 都给**，否则客户端无法迁移以 id 为键的缓存
    /// （缩略图、选中集、排序位置）。
    Renamed {
        from: FileId,
        from_path: VfsPath,
        to: FileId,
        to_path: VfsPath,
    },
    Deleted {
        id: FileId,
        path: VfsPath,
    },
    /// 整棵子树失效：别猜，重读。
    Invalid,
}

impl Event {
    /// 受影响的路径（`Invalid` 没有——它说的是"这一片都不作数了"）。
    pub fn path(&self) -> Option<&VfsPath> {
        match self {
            Self::Created { path, .. }
            | Self::Changed { path, .. }
            | Self::Deleted { path, .. } => Some(path),
            Self::Renamed { to_path, .. } => Some(to_path),
            Self::Invalid => None,
        }
    }

    /// 事件里的 id（`Renamed` 给新的那个）。
    pub fn id(&self) -> Option<&FileId> {
        match self {
            Self::Created { id, .. } | Self::Changed { id, .. } | Self::Deleted { id, .. } => {
                Some(id)
            }
            Self::Renamed { to, .. } => Some(to),
            Self::Invalid => None,
        }
    }
}

/// 进度。**是契约**：长操作必须发（`docs/25` §3 C6 规则 5）。
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    pub done: u64,
    /// 总量未知时是 `None`——UI 该显示不确定进度条，而不是假装知道。
    pub total: Option<u64>,
    /// 当前在处理的条目（可选，用于状态栏）。
    pub current: Option<VfsPath>,
}

impl Progress {
    /// 0.0..=1.0；总量未知时 `None`。
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return Some(1.0);
        }
        Some((self.done as f64 / total as f64).clamp(0.0, 1.0))
    }
}

/// 一次流式操作的收尾统计（枚举或传输都发它）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Summary {
    pub entries: u64,
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> VfsPath {
        VfsPath::new(s).unwrap()
    }

    #[test]
    fn rename_carries_both_ids() {
        let e = Event::Renamed {
            from: FileId::from_u64(1),
            from_path: p("/a"),
            to: FileId::from_u64(1),
            to_path: p("/b"),
        };
        assert_eq!(e.path().unwrap().as_str(), "/b");
        assert_eq!(e.id(), Some(&FileId::from_u64(1)));
    }

    #[test]
    fn invalid_has_no_path() {
        assert_eq!(Event::Invalid.path(), None);
        assert_eq!(Event::Invalid.id(), None);
    }

    #[test]
    fn progress_fraction_handles_unknown_and_zero_total() {
        assert_eq!(
            Progress {
                done: 5,
                total: None,
                current: None
            }
            .fraction(),
            None
        );
        assert_eq!(
            Progress {
                done: 0,
                total: Some(0),
                current: None
            }
            .fraction(),
            Some(1.0)
        );
        assert_eq!(
            Progress {
                done: 5,
                total: Some(10),
                current: None
            }
            .fraction(),
            Some(0.5)
        );
        // 超出总量也不许给出 >1（后端重试会重复计数）
        assert_eq!(
            Progress {
                done: 12,
                total: Some(10),
                current: None
            }
            .fraction(),
            Some(1.0)
        );
    }
}
