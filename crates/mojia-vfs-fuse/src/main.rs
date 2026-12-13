//! `mojia-vfs-view <挂载点>`：把 mojia 的命名空间挂成一个只读目录树。
//!
//! 给终端、`cp`、编辑器、GIMP 这类只认本地路径的程序用（`docs/25` §4.5）。
//! 它不自己连后端：底下就是 `vfsd` 和它已经拉起的 worker。

use std::path::PathBuf;

fn main() -> std::process::ExitCode {
    let Some(mountpoint) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("用法：mojia-vfs-view <挂载点>");
        return std::process::ExitCode::from(2);
    };
    if !mountpoint.is_dir() {
        eprintln!("{}：不是目录", mountpoint.display());
        return std::process::ExitCode::from(2);
    }

    let client = match mojia_vfs::Client::new() {
        Ok(client) => client,
        Err(error) => {
            eprintln!("连不上 vfsd：{error}");
            return std::process::ExitCode::from(1);
        }
    };

    let live = match mojia_vfs_fuse::View::new(client).mount(&mountpoint) {
        Ok(live) => live,
        Err(error) => {
            eprintln!("挂不上 {}：{error}", mountpoint.display());
            return std::process::ExitCode::from(1);
        }
    };
    eprintln!("已挂载 {}（Ctrl+C 卸载）", live.mountpoint().display());

    // 等信号：drop `live` 就会卸载
    let (tx, rx) = std::sync::mpsc::channel();
    ctrlc(tx);
    let _ = rx.recv();
    drop(live);
    std::process::ExitCode::SUCCESS
}

/// 最小的 Ctrl+C/TERM 处理：不用第三方 crate，只为"能干净卸载"。
fn ctrlc(tx: std::sync::mpsc::Sender<()>) {
    use std::sync::OnceLock;
    static SENDER: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();
    let _ = SENDER.set(tx);

    extern "C" fn handler(_signal: libc::c_int) {
        if let Some(tx) = SENDER.get() {
            let _ = tx.send(());
        }
    }
    let handler: extern "C" fn(libc::c_int) = handler;
    unsafe {
        libc::signal(libc::SIGINT, handler as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handler as *const () as libc::sighandler_t);
    }
}
