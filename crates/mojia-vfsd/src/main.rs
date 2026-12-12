//! `mojia-vfsd` —— 会话内单实例的权威进程。
//!
//! ```text
//! mojia-vfsd [--socket-dir DIR]
//! ```
//!
//! 通常**不需要手动启动**：客户端连不上 `vfsd.sock` 时会自己 spawn 它（`docs/25` D15），
//! 已经有一个在跑时新实例直接退出（0）。

use std::path::PathBuf;

use mojia_vfs_proto::control;

fn main() -> std::process::ExitCode {
    let mut dir: Option<PathBuf> = None;
    let mut worker: Option<PathBuf> = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--socket-dir" => match it.next() {
                Some(v) => dir = Some(PathBuf::from(v)),
                None => {
                    eprintln!("mojia-vfsd: --socket-dir 缺少值");
                    return std::process::ExitCode::FAILURE;
                }
            },
            "--worker" => match it.next() {
                Some(v) => worker = Some(PathBuf::from(v)),
                None => {
                    eprintln!("mojia-vfsd: --worker 缺少值");
                    return std::process::ExitCode::FAILURE;
                }
            },
            "-h" | "--help" => {
                println!("用法：mojia-vfsd [--socket-dir DIR] [--worker PATH]");
                return std::process::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("mojia-vfsd: 不认识的参数：{other}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("mojia-vfsd: 起不了 runtime：{e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let dir = dir.unwrap_or_else(control::socket_dir);
    let mut daemon = mojia_vfsd::Daemon::new(dir);
    if let Some(worker) = worker {
        daemon = daemon.with_worker(worker);
    }
    let daemon = std::sync::Arc::new(daemon);

    match rt.block_on(daemon.serve()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mojia-vfsd: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
