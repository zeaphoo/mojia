//! 控制面：挂载表、凭据、worker 生命周期。
//!
//! 与数据面**故意不同**：这里是行分隔 JSON，一次几条，`socat`/`jq` 就能手工调试
//! （`docs/25` §4.4）。数据面是 CBOR + fd，那是每秒几千条的路径，不需要人读。
//!
//! ## 谁说什么
//!
//! | 方向 | 消息 |
//! |---|---|
//! | 客户端 → `vfsd` | `Hello` / `Mount` / `Unmount` / `Eject` / `ListMounts` / `Credentials` |
//! | `vfsd` → 客户端 | `HelloReply` / `MountAdded` / `MountRemoved` / `Mounts` / `CredentialsRequest` / `Error` |
//!
//! **卷不经过这里**：卷清单/挂载/弹出由 `mojia-udisks` 直连完成（`docs/25` §1.2），
//! `vfsd` 只在需要时收一个 `Mount{spec}`。否则它就得维护 udisks 的完整状态机，
//! 而那是另一个服务的事。
//!
//! ## 为什么 `MountAdded` 要带 socket 路径
//!
//! 因为客户端**直连 worker** 拿数据（`docs/25` §4.2）。`vfsd` 只负责"这个 spec
//! 现在是哪个 mount id、它的 worker 在哪、能力如何"，之后枚举与句柄 I/O 不经过它——
//! 权威不碰可能阻塞的 I/O。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::caps::Caps;
use crate::error::Error;
use crate::id::MountId;
use crate::spec::MountSpec;
use crate::wire::ReqId;

/// 一条控制面消息 = 请求编号 + 正文。
///
/// 行分隔 JSON：一行一帧，`req` 用来把回答对上请求（`ReqId::NONE` 表示主动推送）。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ControlFrame {
    pub req: ReqId,
    pub body: ControlBody,
}

impl ControlFrame {
    pub fn new(req: ReqId, body: ControlBody) -> Self {
        Self { req, body }
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("控制面消息一定能序列化")
    }

    pub fn decode(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlBody {
    // ── 握手 ──
    Hello {
        proto: u16,
    },
    HelloReply {
        proto: u16,
    },

    // ── 挂载表 ──
    Mount {
        spec: MountSpec,
        /// 凭据（`user`/`password`/`key`/…）。
        ///
        /// **由调用方提供**：弹窗在应用进程里，`vfsd` 只把它转交给 worker。
        /// 空表示"这个后端不需要凭据"（本地）或"从 keyring 取"（V3）。
        #[serde(default)]
        credentials: BTreeMap<String, String>,
    },
    /// 回答 `Mount`。带上 `socket`，客户端之后直连它。
    MountAdded {
        id: MountId,
        spec: MountSpec,
        caps: Caps,
        socket: PathBuf,
    },
    Unmount {
        spec: MountSpec,
        /// 有打开句柄时也强拆。`false` 时若还有客户端在用，`vfsd` 会拒绝。
        force: bool,
    },
    MountRemoved {
        id: MountId,
        reason: String,
    },
    Eject {
        spec: MountSpec,
    },
    ListMounts,
    Mounts {
        entries: Vec<MountEntry>,
    },

    // ── 凭据（提示界面在**调用方进程**，vfsd 只转发）──
    Credentials {
        req: ReqId,
        fields: BTreeMap<String, String>,
    },
    CredentialsRequest {
        req: ReqId,
        host: String,
        user: String,
        /// 是不是重试（第一次输错了）。
        retry: bool,
        error: Option<String>,
    },

    Error {
        error: Error,
    },
}

/// 挂载表里的一行。
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MountEntry {
    pub id: MountId,
    pub spec: MountSpec,
    pub caps: Caps,
    pub socket: PathBuf,
}

/// `$XDG_RUNTIME_DIR/mojia-vfs`。
///
/// 没有 `XDG_RUNTIME_DIR` 时退回 `/run/user/<uid>`——不能退回 `/tmp`：
/// 那是共享目录，把数据面 socket 放进去等于把自己的文件系统摆在别人门口。
pub fn socket_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("mojia-vfs");
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/run/user/{uid}/mojia-vfs"))
}

/// 控制面 socket 的路径。
pub fn control_socket() -> PathBuf {
    socket_dir().join("vfsd.sock")
}

/// 某个挂载的数据面 socket 路径。
pub fn mount_socket(id: MountId) -> PathBuf {
    socket_dir().join(format!("{id}.sock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::BackendId;

    #[test]
    fn frames_roundtrip_as_one_json_line() {
        let spec = MountSpec::new(BackendId::Sftp)
            .with("host", "nas")
            .with("user", "alice");
        let f = ControlFrame::new(
            ReqId::new(3),
            ControlBody::Mount {
                spec: spec.clone(),
                credentials: BTreeMap::new(),
            },
        );
        let line = f.encode();
        assert!(!line.contains('\n'), "一行一帧，不能带换行");
        assert_eq!(ControlFrame::decode(&line).unwrap(), f);

        // 回答也走同一条路
        let added = ControlFrame::new(
            ReqId::new(3),
            ControlBody::MountAdded {
                id: MountId::from_raw(7),
                spec,
                caps: Caps::read_only(crate::SeekCaps::Random, crate::WatchCaps::Ids),
                socket: PathBuf::from("/run/user/1000/mojia-vfs/m7.sock"),
            },
        );
        let line = added.encode();
        assert_eq!(ControlFrame::decode(&line).unwrap(), added);
    }

    #[test]
    fn bodies_are_tagged_by_type() {
        let line = ControlFrame::new(ReqId::NONE, ControlBody::ListMounts).encode();
        assert!(line.contains("\"type\":\"list_mounts\""), "{line}");
    }

    #[test]
    fn socket_paths_are_per_mount() {
        let a = mount_socket(MountId::from_raw(1));
        let b = mount_socket(MountId::from_raw(2));
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(socket_dir().as_path()));
        assert_eq!(control_socket().file_name().unwrap(), "vfsd.sock");
    }
}
