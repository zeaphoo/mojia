//! `org.freedesktop.IBus.Service` — the ownership/cleanup interface shared by
//! every IBus object.
//!
//! libibus calls `Destroy` on a remote object when the proxy that owns it is
//! disposed (input context closed, engine switched, ibus-daemon shutting
//! down). We use it to unexport the object so per-context engine state does not
//! leak for the lifetime of the process.
//!
//! zbus only allows one `#[interface]` impl per Rust type, and the engine needs
//! both `org.freedesktop.IBus.Engine` and `org.freedesktop.IBus.Service` at the
//! same object path. Hence this small wrapper type, registered alongside the
//! engine/factory object at the same path.

use zbus::names::InterfaceName;
use zbus::Connection;

pub struct ServiceIface {
    path: String,
    /// Interfaces to unexport when `Destroy` is called.
    interfaces: &'static [&'static str],
}

impl ServiceIface {
    pub fn new(path: impl Into<String>, interfaces: &'static [&'static str]) -> Self {
        Self {
            path: path.into(),
            interfaces,
        }
    }
}

#[zbus::interface(name = "org.freedesktop.IBus.Service")]
impl ServiceIface {
    async fn destroy(&self, #[zbus(connection)] connection: &Connection) {
        let path = self.path.clone();
        let interfaces = self.interfaces;
        let connection = connection.clone();

        // Remove the interfaces from a separate task: the object server is
        // currently dispatching a call on this very object, and taking its
        // write lock here would deadlock.
        let remove = async move {
            for name in interfaces {
                let name = InterfaceName::from_static_str_unchecked(name);
                if let Err(err) = connection
                    .object_server()
                    .remove_named(path.clone(), name)
                    .await
                {
                    tracing::debug!(%path, error = %err, "failed to unexport interface");
                }
            }
            tracing::debug!(%path, "object destroyed");
        };

        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(remove);
            }
            Err(_) => remove.await,
        }
    }
}
