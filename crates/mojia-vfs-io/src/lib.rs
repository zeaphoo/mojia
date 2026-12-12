//! 原始 socket I/O：`sendmsg`/`recvmsg` + `SCM_RIGHTS`。
//!
//! 单独一层，因为**客户端与 worker 都要用**：客户端要收 `Opened` 带过来的数据 fd，
//! worker 要发它。放进 `mojia-vfs-backend` 会让客户端链接 `Backend` trait；放进
//! `mojia-vfs-proto` 会破坏"proto 零 I/O"。
//!
//! tokio 的 `UnixStream` 没有"带 fd 收发"的接口，所以这一层直接落在 libc 上，
//! 但**仍然由 tokio 的 `AsyncFd` 驱动**：不自己写 epoll，也不阻塞 runtime 线程。
//!
//! 三个容易错的点，都在这里一次性处理掉：
//!
//! 1. **fd 只能随数据一起走**：`SCM_RIGHTS` 附着在某个 `sendmsg` 上，收端在
//!    那一次 `recvmsg` 里拿到它。所以"先发一个只有 fd 的包"是不存在的形态。
//! 2. **流式 socket 会半包**：`sendmsg` 可能只写出去一部分，`recvmsg` 可能只读到
//!    半个帧。所以发送端循环写完，接收端由调用方维护累积缓冲（[`FrameReader`]）。
//! 3. **fd 泄漏**：收到的 fd 一律 `MSG_CMSG_CLOEXEC`，并且用 `OwnedFd` 接住——
//!    没人持有就会自动关掉，而不是在 `RawFd` 里躺着。

use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

/// 一条消息里最多带几个 fd。协议约定 ≤4（`docs/25` §5.3）。
pub const MAX_FDS: usize = 4;

const CMSG_BUF: usize = 128;

fn cmsg_space(nfds: usize) -> usize {
    unsafe { libc::CMSG_SPACE((nfds * std::mem::size_of::<RawFd>()) as libc::c_uint) as usize }
}

/// 写一整段数据；`fds` 只在第一次 `sendmsg` 上附带（流式 socket 的部分写会
/// 把 cmsg 拆散，第二次再带就会重复发送同一个 fd）。
///
/// 返回写出的字节数；`EAGAIN` 原样返回给调用方（由 `AsyncFd` 的可写事件重试）。
pub fn send_all(fd: RawFd, data: &[u8], fds: &[RawFd]) -> io::Result<usize> {
    debug_assert!(fds.len() <= MAX_FDS);
    let mut written = 0;
    let mut fds = fds;
    while written < data.len() {
        let mut iov = libc::iovec {
            iov_base: data[written..].as_ptr() as *mut libc::c_void,
            iov_len: data.len() - written,
        };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;

        let mut cbuf = [0u8; CMSG_BUF];
        if !fds.is_empty() {
            let space = cmsg_space(fds.len());
            debug_assert!(space <= cbuf.len());
            msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
            msg.msg_controllen = space as _;
            unsafe {
                let cmsg = libc::CMSG_FIRSTHDR(&msg);
                (*cmsg).cmsg_level = libc::SOL_SOCKET;
                (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as libc::c_uint) as _;
                std::ptr::copy_nonoverlapping(
                    fds.as_ptr() as *const u8,
                    libc::CMSG_DATA(cmsg),
                    std::mem::size_of_val(fds),
                );
            }
        }

        let n = unsafe { libc::sendmsg(fd, &msg, libc::MSG_NOSIGNAL) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if written > 0 && e.kind() == io::ErrorKind::WouldBlock {
                // 已经写出去一部分：剩下的留给下一次可写事件
                return Ok(written);
            }
            return Err(e);
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "socket 写不进去"));
        }
        written += n as usize;
        // fd 已经随第一批字节送出去了
        fds = &[];
    }
    Ok(written)
}

/// 读一次；返回读到的字节数（0 = 对端关闭），并把随行的 fd 收进 `fds`。
pub fn recv_once(fd: RawFd, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr() as *mut libc::c_void,
        iov_len: buf.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;

    let mut cbuf = [0u8; CMSG_BUF];
    msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = cbuf.len() as _;

    let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }

    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let header = libc::CMSG_LEN(0) as usize;
                let payload = (*cmsg).cmsg_len as usize - header;
                let count = payload / std::mem::size_of::<RawFd>();
                let data = libc::CMSG_DATA(cmsg);
                for i in 0..count {
                    let mut raw: RawFd = -1;
                    std::ptr::copy_nonoverlapping(
                        data.add(i * std::mem::size_of::<RawFd>()),
                        &mut raw as *mut RawFd as *mut u8,
                        std::mem::size_of::<RawFd>(),
                    );
                    if raw >= 0 {
                        fds.push(OwnedFd::from_raw_fd(raw));
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    Ok(n as usize)
}

/// 同 uid 校验：只接受同一用户发起的连接。
///
/// 数据面 socket 已经是 `0600`、目录 `0700`，这一层是双保险——`$XDG_RUNTIME_DIR`
/// 被挂错、或者有人把 socket 挪到别处时，仍然不会让别的用户接到别人的文件系统上。
pub fn peer_uid(fd: RawFd) -> io::Result<u32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

pub fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    fn pair() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as RawFd; 2];
        let rc = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) };
        assert_eq!(rc, 0, "{}", io::Error::last_os_error());
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn fd_travels_with_data() {
        let (a, b) = pair();
        let devnull = std::fs::File::open("/dev/null").unwrap();
        let sent = send_all(a.as_raw_fd(), b"hi", &[devnull.as_raw_fd()]).unwrap();
        assert_eq!(sent, 2);

        let mut buf = [0u8; 16];
        let mut fds = Vec::new();
        let n = recv_once(b.as_raw_fd(), &mut buf, &mut fds).unwrap();
        assert_eq!(&buf[..n], b"hi");
        assert_eq!(fds.len(), 1);
        // 收到的确实是一个可用的 fd
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::fstat(fds[0].as_raw_fd(), &mut st) }, 0);
        assert!(st.st_mode > 0);
    }

    #[test]
    fn multiple_fds_in_one_message() {
        let (a, b) = pair();
        let f1 = std::fs::File::open("/dev/null").unwrap();
        let f2 = std::fs::File::open("/dev/zero").unwrap();
        send_all(a.as_raw_fd(), b"x", &[f1.as_raw_fd(), f2.as_raw_fd()]).unwrap();
        let mut buf = [0u8; 4];
        let mut fds = Vec::new();
        recv_once(b.as_raw_fd(), &mut buf, &mut fds).unwrap();
        assert_eq!(fds.len(), 2);
    }

    #[test]
    fn no_fds_means_no_fds() {
        let (a, b) = pair();
        send_all(a.as_raw_fd(), b"plain", &[]).unwrap();
        let mut buf = [0u8; 8];
        let mut fds = Vec::new();
        let n = recv_once(b.as_raw_fd(), &mut buf, &mut fds).unwrap();
        assert_eq!(&buf[..n], b"plain");
        assert!(fds.is_empty());
    }

    #[test]
    fn peer_uid_is_our_own_uid() {
        let (a, b) = pair();
        let uid = unsafe { libc::getuid() };
        assert_eq!(peer_uid(b.as_raw_fd()).unwrap(), uid);
        // 两端都能问（SO_PEERCRED 对 socketpair 也有效）
        assert_eq!(peer_uid(a.as_raw_fd()).unwrap(), uid);
    }

    #[test]
    fn nonblocking_send_reports_partial_write() {
        let (a, b) = pair();
        set_nonblocking(a.as_raw_fd()).unwrap();
        set_nonblocking(b.as_raw_fd()).unwrap();
        let data = vec![7u8; 1 << 20];
        // 非阻塞 + 对端不读：必然只写出去一部分，不能死循环也不能丢
        let n = send_all(a.as_raw_fd(), &data, &[]).unwrap();
        assert!(n > 0 && n < data.len(), "非阻塞下不该一次写完：{n}");
    }
}
