//! 跨 mount 的复制/移动。
//!
//! 同 mount 的传输交给 worker（服务端语义：SMB 的 rename、SFTP 的 rename 等）。
//! 但**两个 worker 之间没有共享内存也没有中转协议**，所以跨 mount 只能由客户端
//! 把字节从一个 worker 的 fd 搬到另一个 worker 的 fd——这正是 `docs/25` §4.2
//! 说的"客户端不参与**服务端语义**"，而不是"客户端不许搬字节"。
//!
//! 语义与同 mount 一致：先写目标端临时名再改名、逐条如实、全程可取消、
//! `ConflictPolicy::Ask` 由调用方先展开。

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use mojia_vfs_proto::{
    AttrSet, ConflictPolicy, EntryKind, Error, ErrorKind, Location, MountId, OpenMode, Progress,
    TransferMode, TransferOutcome, TransferPlan, TransferReport, VfsPath,
};

use crate::listing::TransferEvent;
use crate::materialize::unique_name;
use crate::{Client, Mounted};

/// 把 `plan` 跑完，逐条结果通过 `tx` 发出去。
pub(crate) fn run(
    client: Client,
    plan: TransferPlan,
    cancel: Arc<AtomicBool>,
    tx: Sender<TransferEvent>,
) {
    if plan.on_conflict == ConflictPolicy::Ask {
        let _ = tx.send(TransferEvent::Failed(Error::new(
            ErrorKind::NotSupported,
            "ConflictPolicy::Ask 要客户端先展开成具体策略",
        )));
        return;
    }

    let mounts = match client.mounts() {
        Ok(entries) => entries,
        Err(error) => {
            let _ = tx.send(TransferEvent::Failed(error));
            return;
        }
    };

    let total = plan.items.len() as u64;
    let mut bytes_done: u64 = 0;
    let mut report = TransferReport::default();

    for (i, item) in plan.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.items.push(TransferOutcome::Failed(Error::of(ErrorKind::Cancelled)));
            continue;
        }
        let _ = tx.send(TransferEvent::Progress(Progress {
            done: i as u64,
            total: Some(total),
            current: Some(item.from.path.clone()),
        }));

        // 同一个 mount：交给 worker，别在这里重复实现服务端语义
        if item.from.mount == item.to.mount {
            let single = TransferPlan {
                items: vec![item.clone()],
                mode: plan.mode,
                on_conflict: plan.on_conflict,
            };
            match mounted_by(&mounts, client.clone(), item.from.mount) {
                Ok(mounted) => match mounted.transfer(single) {
                    Ok(transfer) => match transfer.finish() {
                        Ok(sub) => {
                            if let Some(first) = sub.items.into_iter().next() {
                                bytes_done += outcome_bytes(&first);
                                report.items.push(first);
                            }
                        }
                        Err(error) => report.items.push(TransferOutcome::Failed(error)),
                    },
                    Err(error) => report.items.push(TransferOutcome::Failed(error)),
                },
                Err(error) => report.items.push(TransferOutcome::Failed(error)),
            }
            continue;
        }

        // 跨 mount：两个 worker 的 fd 之间搬
        let outcome = match (
            mounted_by(&mounts, client.clone(), item.from.mount),
            mounted_by(&mounts, client.clone(), item.to.mount),
        ) {
            (Ok(from), Ok(to)) => {
                let mut tick = |n: u64| {
                    let _ = tx.send(TransferEvent::Progress(Progress {
                        done: bytes_done + n,
                        total: None,
                        current: Some(item.from.path.clone()),
                    }));
                };
                match pump(
                    &from,
                    &item.from.path,
                    &to,
                    &item.to.path,
                    plan.mode,
                    plan.on_conflict,
                    &cancel,
                    &mut tick,
                ) {
                    Ok(Some((target, bytes))) => {
                        bytes_done += bytes;
                        TransferOutcome::Done {
                            to: Location::new(item.to.mount, target),
                            bytes,
                        }
                    }
                    Ok(None) => TransferOutcome::Skipped,
                    Err(error) => TransferOutcome::Failed(error),
                }
            }
            (Err(error), _) | (_, Err(error)) => TransferOutcome::Failed(error),
        };
        report.items.push(outcome);
    }

    let _ = tx.send(TransferEvent::Progress(Progress {
        done: bytes_done,
        total: Some(bytes_done.max(1)),
        current: None,
    }));
    let _ = tx.send(TransferEvent::Done(report));
}

fn outcome_bytes(outcome: &TransferOutcome) -> u64 {
    match outcome {
        TransferOutcome::Done { bytes, .. } => *bytes,
        _ => 0,
    }
}

/// `MountId` → `Mounted`。挂载表是权威，客户端只做一次查找。
fn mounted_by(
    entries: &[mojia_vfs_proto::MountEntry],
    client: Client,
    id: MountId,
) -> Result<Arc<Mounted>, Error> {
    let entry = entries
        .iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| Error::new(ErrorKind::NotMounted, "目标挂载已经不在了"))?;
    client.mount(entry.spec.clone())
}

/// 一个条目：读源、写目标的临时名、改名、必要时删源。
///
/// `Ok(None)` = 按冲突策略跳过。
#[allow(clippy::too_many_arguments)]
fn pump(
    from: &Arc<Mounted>,
    from_path: &VfsPath,
    to: &Arc<Mounted>,
    to_path: &VfsPath,
    mode: TransferMode,
    policy: ConflictPolicy,
    cancel: &Arc<AtomicBool>,
    tick: &mut (dyn FnMut(u64) + Send),
) -> Result<Option<(VfsPath, u64)>, Error> {
    // 跨 mount 只搬文件：目录要递归，那是"在目标上重建子树 + 逐文件"，
    // 与同 mount 的能力也不对等（worker 的 copy 也只处理文件）。
    let info = from.query(from_path, AttrSet::BASIC)?;
    if info.kind == EntryKind::Dir {
        return Err(Error::new(
            ErrorKind::NotSupported,
            "跨挂载暂时只搬文件；目录请逐项复制",
        ));
    }

    // 冲突：目标在不在
    let target = match to.query(to_path, AttrSet::BASIC) {
        Err(error) if error.kind == ErrorKind::NotFound => to_path.clone(),
        Err(error) => return Err(error),
        Ok(_) => match policy {
            ConflictPolicy::Skip => return Ok(None),
            ConflictPolicy::Overwrite => to_path.clone(),
            ConflictPolicy::Rename => unique_name(to.as_ref(), to_path)?,
            ConflictPolicy::Ask => {
                return Err(Error::new(
                    ErrorKind::NotSupported,
                    "ConflictPolicy::Ask 要客户端先展开成具体策略",
                ))
            }
        },
    };

    // 目标端的临时名：中途失败不会留下"看起来完整"的文件
    let name = target.name().unwrap_or("file");
    let temp: VfsPath = target
        .parent()
        .unwrap_or_else(VfsPath::root)
        .join(&format!(".{name}.mojia-part"))
        .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))?;

    let mut source = from.open(from_path, OpenMode::READ)?;
    let mut sink = to.open(
        &temp,
        OpenMode::WRITE | OpenMode::CREATE | OpenMode::TRUNCATE,
    )?;

    let mut buffer = vec![0u8; 64 * 1024];
    let mut written: u64 = 0;
    let result = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(Error::of(ErrorKind::Cancelled));
        }
        let n = match source.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(error) => break Err(Error::new(ErrorKind::Io, error.to_string())),
        };
        if let Err(error) = sink.write_all(&buffer[..n]) {
            break Err(Error::new(ErrorKind::Io, error.to_string()));
        }
        written += n as u64;
        tick(n as u64);
    };
    // 句柄是显式的一帧：drop 就会发 `Close`（`docs/25` B4）
    drop(sink);
    drop(source);

    match result {
        Ok(()) => {
            if target != *to_path {
                // 覆盖/改名：目标可能已经存在，先删再改名（SFTP 的 rename 语义）
                if to.query(&target, AttrSet::BASIC).is_ok() {
                    let _ = to.delete(&target);
                }
            } else if to.query(&target, AttrSet::BASIC).is_ok() {
                let _ = to.delete(&target);
            }
            to.rename(&temp, &target)?;

            if mode == TransferMode::Move {
                // 复制成功之后才删源：宁可留一份，也不要两边都没有
                from.delete(from_path)?;
            }
            Ok(Some((target, written)))
        }
        Err(error) => {
            // 把自己造的半成品清掉
            let _ = to.delete(&temp);
            Err(error)
        }
    }
}

/// 给 `Transfer` 用：一个还没开始就可能被取消的状态。
pub(crate) type CancelFlag = Arc<AtomicBool>;

pub(crate) fn flag() -> CancelFlag {
    Arc::new(AtomicBool::new(false))
}
