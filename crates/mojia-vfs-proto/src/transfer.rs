//! 复制/移动：**一等公民**。
//!
//! 为什么不是"客户端读一个写一个"：那样跨 sftp 复制 1000 个小文件要 2000 次往返，
//! 而且中途失败会留下半棵树；同 mount 时服务端本来就有 `COPY`/`MOVE`（SMB、DAV），
//! 用不上就白白慢一个数量级（`docs/25` §3 C4）。
//!
//! 三种执行者，同一套类型：
//!
//! | 场景 | 谁做 |
//! |---|---|
//! | 同 mount | worker（服务端语义优先，退化才读+写） |
//! | 跨 mount | `vfsd` 用两个句柄中转，客户端不参与 |
//! | 客户端自己写文件 | **不走这里**（那是 C3 的句柄 I/O） |
//!
//! 条目用 [`Location`] 而不是 `VfsPath`：跨 mount 的复制/移动是终态能力
//! （`docs/25` §9 V3），类型现在就得能表达，否则到时候要改协议。

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::path::Location;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Copy,
    Move,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Skip,
    /// 目标已存在时自动改名（`a (1).txt`）。
    Rename,
    Overwrite,
    /// 逐个问用户。
    ///
    /// **需要一问一答**：worker 发 `ConflictAsk`，客户端回 `ConflictAnswer`。
    /// 没实现这条链路的后端/版本不许接受 `Ask`（客户端应在发请求前把它展开成
    /// 具体策略），否则会卡在一个永远等不到回答的循环里（`docs/25` B6）。
    Ask,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TransferItem {
    pub from: Location,
    pub to: Location,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TransferPlan {
    pub items: Vec<TransferItem>,
    pub mode: TransferMode,
    pub on_conflict: ConflictPolicy,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TransferOutcome {
    Done {
        /// 实际落点（`ConflictPolicy::Rename` 时会和请求的不同）。
        to: Location,
        bytes: u64,
    },
    Skipped,
    Failed(Error),
}

/// 逐条结果。**不许折叠成一个 `Result`**：一半成功一半失败是常态
/// （`docs/25` §3 C4 不变量 ③）。
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct TransferReport {
    pub items: Vec<TransferOutcome>,
}

impl TransferReport {
    pub fn is_all_ok(&self) -> bool {
        !self
            .items
            .iter()
            .any(|i| matches!(i, TransferOutcome::Failed(_)))
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        let mut done = 0;
        let mut skipped = 0;
        let mut failed = 0;
        for i in &self.items {
            match i {
                TransferOutcome::Done { .. } => done += 1,
                TransferOutcome::Skipped => skipped += 1,
                TransferOutcome::Failed(_) => failed += 1,
            }
        }
        (done, skipped, failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::VfsPath;
    use crate::MountId;

    fn loc(mount: u64, p: &str) -> Location {
        Location::new(MountId::from_raw(mount), VfsPath::new(p).unwrap())
    }

    #[test]
    fn report_keeps_per_item_failures() {
        let report = TransferReport {
            items: vec![
                TransferOutcome::Done {
                    to: loc(1, "/b"),
                    bytes: 10,
                },
                TransferOutcome::Skipped,
                TransferOutcome::Failed(Error::of(crate::ErrorKind::PermissionDenied)),
            ],
        };
        assert!(!report.is_all_ok());
        assert_eq!(report.counts(), (1, 1, 1));
    }

    #[test]
    fn plan_can_express_cross_mount() {
        let plan = TransferPlan {
            items: vec![TransferItem {
                from: loc(1, "/a"),
                to: loc(2, "/a"),
            }],
            mode: TransferMode::Move,
            on_conflict: ConflictPolicy::Skip,
        };
        assert_ne!(plan.items[0].from.mount, plan.items[0].to.mount);
    }
}
