//! `mojia-vfsd-sftp` —— SFTP 后端的 worker 进程。
//!
//! ```text
//! mojia-vfsd-sftp --socket <path> --mount <n>
//! ```
//!
//! 凭据从 fd 3 的匿名管道读（`vfsd` 用 `pre_exec` 把它放到 3 号位），
//! 不进 argv、不进环境变量。

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

use mojia_vfs_backend::serve_at;
use mojia_vfs_proto::{Error, ErrorKind, MountId, MountSpec};

fn main() -> std::process::ExitCode {
    let mut socket: Option<PathBuf> = None;
    let mut mount: Option<MountId> = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--socket" => socket = it.next().map(PathBuf::from),
            "--mount" => {
                mount = it
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .map(MountId::from_raw);
            }
            other => {
                eprintln!("mojia-vfsd-sftp: 不认识的参数：{other}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }
    let (Some(socket), Some(mount)) = (socket, mount) else {
        eprintln!("用法：mojia-vfsd-sftp --socket <path> --mount <n>");
        return std::process::ExitCode::FAILURE;
    };

    // 凭据：fd 3（`vfsd` 放好的）。读不到就是空表，连接会以 AuthFailed 结束。
    let credentials = read_credentials();
    let spec = spec_from_env(&socket);

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            eprintln!("mojia-vfsd-sftp: 起不了 runtime：{error}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let result = rt.block_on(async move {
        let backend = mojia_vfsd_sftp::SftpBackend::connect(spec, &credentials).await?;
        serve_at(Arc::new(backend), mount, &socket)
            .await
            .map_err(|error| Error::new(ErrorKind::Io, error.to_string()))
    });

    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mojia-vfsd-sftp: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn read_credentials() -> std::collections::HashMap<String, String> {
    let Ok(fd) = std::env::var("MOJIA_VFS_CREDENTIALS_FD") else {
        return Default::default();
    };
    let Ok(fd) = fd.parse::<i32>() else {
        return Default::default();
    };
    let mut file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    serde_json::from_str(&text).unwrap_or_default()
}

/// 挂载描述由 `vfsd` 通过 `MOJIA_VFS_SPEC` 传进来（JSON）。
///
/// 为什么不是命令行参数：spec 里有主机名/用户名/端口，`/proc/<pid>/cmdline` 是
/// 同 uid 可读的——虽然这些不是密码，但也没理由公开。
fn spec_from_env(socket: &std::path::Path) -> MountSpec {
    std::env::var("MOJIA_VFS_SPEC")
        .ok()
        .and_then(|text| serde_json::from_str::<MountSpec>(&text).ok())
        .unwrap_or_else(|| {
            eprintln!(
                "mojia-vfsd-sftp: 没有 MOJIA_VFS_SPEC（socket {}），按本机回环处理",
                socket.display()
            );
            MountSpec::new(mojia_vfs_proto::BackendId::Sftp).with("host", "localhost")
        })
}
