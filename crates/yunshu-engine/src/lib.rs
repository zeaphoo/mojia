//! yunshu-engine: the Yunshu IBus engine.
//!
//! This crate is deliberately thin. It owns exactly one D-Bus process which
//! `ibus-daemon` spawns (see `data/yunshu.xml`), exports an
//! `org.freedesktop.IBus.Factory`, and creates one `org.freedesktop.IBus.Engine`
//! object per input context. All input-method logic lives in `yunshu-core`.
//!
//! There is no private socket, no background daemon and no custom IPC protocol:
//! D-Bus is the IPC and `ibus-daemon` is the process manager.

pub mod bus;
pub mod dict;
pub mod ibus;

/// Well-known bus name owned by the engine process. Must match the
/// `<name>` field of the installed IBus component XML.
pub const BUS_NAME: &str = "im.yunshu.Yunshu";

/// Object path under which the factory is exported.
pub const FACTORY_PATH: &str = "/org/freedesktop/IBus/Factory";

pub const PACKAGE_NAME: &str = "yunshu";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
