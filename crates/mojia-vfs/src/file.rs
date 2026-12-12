//! 打开的句柄。
//!
//! `File` 同时握着两样东西：**协议里的句柄编号**（`Handle`）和**真实的数据 fd**。
//! 数据读写直接发生在本地进程，worker 不搬字节；`Handle` 只用于 `stat_handle`/`close`。
//!
//! drop 时会发一帧 `Close`：客户端 `close(fd)` 不会通知 worker，少了这条帧，
//! worker 那边就漏一条 fd（`docs/25` §3 C3）。

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::Arc;

use mojia_vfs_proto::{FileInfo, Handle, Message, Rights};

use crate::conn::Conn;

pub struct File {
    inner: std::fs::File,
    handle: Handle,
    rights: Rights,
    info: FileInfo,
    conn: Arc<Conn>,
}

impl File {
    pub(crate) fn new(
        inner: std::fs::File,
        handle: Handle,
        rights: Rights,
        info: FileInfo,
        conn: Arc<Conn>,
    ) -> Self {
        Self {
            inner,
            handle,
            rights,
            info,
            conn,
        }
    }

    /// 协议里的句柄编号（`stat_handle`/`close` 用它，不是 fd）。
    pub fn handle(&self) -> Handle {
        self.handle
    }

    /// **实际**权限。可能比请求的少（只读挂载、服务器锁）。
    pub fn rights(&self) -> Rights {
        self.rights
    }

    /// 打开那一刻的属性快照。
    pub fn info(&self) -> &FileInfo {
        &self.info
    }

    pub fn as_raw_fd(&self) -> RawFd {
        self.inner.as_raw_fd()
    }

    /// 拿到底层的 `std::fs::File`（会先发 `Close`，句柄不再由 `File` 管）。
    pub fn into_std(self) -> std::fs::File {
        let this = std::mem::ManuallyDrop::new(self);
        this.conn.fire(Message::Close {
            handle: this.handle,
        });
        // SAFETY: `this` 不会被 drop（ManuallyDrop），`inner` 只被读一次
        unsafe { std::ptr::read(&this.inner) }
    }
}

impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for File {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for File {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        self.conn.fire(Message::Close {
            handle: self.handle,
        });
    }
}

impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("File")
            .field("handle", &self.handle)
            .field("rights", &self.rights)
            .field("name", &self.info.name)
            .finish()
    }
}
