//! `mojia-vfsd-local` —— 本地后端的 worker 进程。
//!
//! 由 `mojia-vfsd` 拉起，参数只有一个数据面 socket 路径和挂载编号：
//!
//! ```text
//! mojia-vfsd-local --socket $XDG_RUNTIME_DIR/mojia-vfs/m7.sock --mount 7
//! ```
//!
//! 它不做任何"本地特判"：和 sftp/smb 的 worker 一样，只实现 `Backend` 然后交给
//! `serve_at`（`docs/25` §4.2）。

use std::path::PathBuf;

use mojia_vfs_backend::serve_at;
use mojia_vfs_proto::MountId;
use mojia_vfsd_local::LocalBackend;

struct Args {
    socket: PathBuf,
    mount: MountId,
}

fn parse_args() -> Result<Args, String> {
    let mut socket = None;
    let mut mount = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--socket" => socket = it.next().map(PathBuf::from),
            "--mount" => {
                let raw = it.next().ok_or("--mount 缺少值")?;
                let n: u64 = raw
                    .parse()
                    .map_err(|_| format!("--mount 不是数字：{raw}"))?;
                mount = Some(MountId::from_raw(n));
            }
            "-h" | "--help" => {
                return Err("用法：mojia-vfsd-local --socket <path> --mount <n>".into())
            }
            other => return Err(format!("不认识的参数：{other}")),
        }
    }
    Ok(Args {
        socket: socket.ok_or("缺少 --socket")?,
        mount: mount.ok_or("缺少 --mount")?,
    })
}

fn main() -> std::process::ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("mojia-vfsd-local: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let backend = std::sync::Arc::new(LocalBackend::new());
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("mojia-vfsd-local: 起不了 runtime：{e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let r = rt.block_on(serve_at(backend, args.mount, &args.socket));
    match r {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mojia-vfsd-local: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
