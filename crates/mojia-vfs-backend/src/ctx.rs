//! 取消与超时：**协作式**，在操作边界上检查。
//!
//! ## 为什么不是"强行 abort 一个 future"
//!
//! 强行丢弃一个正在 `write` 的 future 会留下半成品文件；VFS 的硬规则是
//! **取消之后不留半成品**（`docs/25` §3 C6 规则 4）。所以取消是一个**标志**：
//!
//! - 后端在每个"可以安全停下"的点调用 [`Ctx::check`]；
//! - 停下时自己清理（删暂存文件、关连接）；
//! - 对阻塞在系统调用里的操作，worker 关掉数据 socket 让它以 `NotMounted` 结束。
//!
//! 超时用同一个机制：`deadline` 到点后 [`Ctx::check`] 返回 `Timeout`。
//! 这比"每个操作外面套一层 `timeout()`"更准——后者会在已经拿到一半数据时切断，
//! 而前者是在后端自己的边界上收尾。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mojia_vfs_proto::{Error, ErrorKind};

/// 一次操作的环境：能否取消、还剩多少时间。
///
/// 克隆是廉价的（共享同一个取消标志），所以可以分发给内部任务。
#[derive(Clone, Debug)]
pub struct Ctx {
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Default for Ctx {
    fn default() -> Self {
        Self::new()
    }
}

impl Ctx {
    /// 不可取消、无超时。只用于测试与"一定会瞬间完成"的调用。
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            deadline: None,
        }
    }

    pub fn with_deadline(after: Duration) -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            deadline: Some(Instant::now() + after),
        }
    }

    /// 拿到一个可以交给别人的触发柄（worker 收到 `Cancel` 帧时用它）。
    pub fn handle(&self) -> CancelHandle {
        CancelHandle(self.cancel.clone())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// 在操作边界上调用。返回 `Err` 时后端必须**清理干净再返回**。
    pub fn check(&self) -> Result<(), Error> {
        if self.is_cancelled() {
            return Err(Error::of(ErrorKind::Cancelled));
        }
        if let Some(deadline) = self.deadline {
            if Instant::now() >= deadline {
                return Err(Error::of(ErrorKind::Timeout));
            }
        }
        Ok(())
    }

    /// 剩余时间。没有 deadline 时是 `None`（不是"无限长"的某个数）。
    pub fn remaining(&self) -> Option<Duration> {
        let deadline = self.deadline?;
        Some(deadline.saturating_duration_since(Instant::now()))
    }

    /// 把 `deadline` 折进一次 socket 读写：`None` 表示不设超时。
    pub fn io_timeout(&self) -> Option<Duration> {
        self.remaining()
    }
}

/// 触发取消。可以在别的线程调用。
#[derive(Clone, Debug)]
pub struct CancelHandle(Arc<AtomicBool>);

impl CancelHandle {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_ctx_is_not_cancelled() {
        let cx = Ctx::new();
        assert!(!cx.is_cancelled());
        assert!(cx.check().is_ok());
        assert_eq!(cx.remaining(), None);
        assert_eq!(cx.io_timeout(), None);
    }

    #[test]
    fn cancel_from_another_handle_is_visible() {
        let cx = Ctx::new();
        let h = cx.handle();
        assert!(cx.check().is_ok());
        h.cancel();
        assert!(cx.is_cancelled());
        assert_eq!(cx.check().unwrap_err().kind, ErrorKind::Cancelled);
        // 克隆共享同一个标志
        assert!(cx.clone().is_cancelled());
    }

    #[test]
    fn deadline_turns_into_timeout_not_cancel() {
        let cx = Ctx::with_deadline(Duration::from_millis(0));
        let err = cx.check().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Timeout);
        assert_eq!(cx.remaining(), Some(Duration::ZERO));
    }

    #[test]
    fn cancel_wins_over_timeout() {
        // 两个都成立时报 Cancelled：用户点了取消，原因就是取消
        let cx = Ctx::with_deadline(Duration::from_millis(0));
        cx.handle().cancel();
        assert_eq!(cx.check().unwrap_err().kind, ErrorKind::Cancelled);
    }
}
