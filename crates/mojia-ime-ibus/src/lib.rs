//! mojia-ime-ibus: the Mojia IBus engine.
//!
//! This crate is deliberately thin. It owns exactly one D-Bus process which
//! `ibus-daemon` spawns (see `data/mojia.xml`), exports an
//! `org.freedesktop.IBus.Factory`, and creates one `org.freedesktop.IBus.Engine`
//! object per input context. All input-method logic lives in `mojia-ime-core`.
//!
//! There is no private socket, no background daemon and no custom IPC protocol:
//! D-Bus is the IPC and `ibus-daemon` is the process manager.

pub mod bus;
pub mod ibus;

/// 词典发现/加载与 Wayland 前端共用同一份实现。
pub use mojia_ime_session::dict;

/// Well-known bus name owned by the engine process. Must match the
/// `<name>` field of the installed IBus component XML.
pub const BUS_NAME: &str = "im.mojia.Mojia";

/// Object path under which the factory is exported.
pub const FACTORY_PATH: &str = "/org/freedesktop/IBus/Factory";

pub const PACKAGE_NAME: &str = "mojia";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
