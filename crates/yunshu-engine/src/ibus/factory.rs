//! `org.freedesktop.IBus.Factory` and the `org.freedesktop.IBus.Service`
//! interface shared with the engine object.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use yunshu_core::Dictionary;
use zbus::zvariant::ObjectPath;
use zbus::{fdo, Connection};

use super::engine::YunshuEngine;

const ENGINE_PATH_PREFIX: &str = "/org/freedesktop/IBus/Engine";

pub struct YunshuFactory {
    dictionary: Option<Arc<Dictionary>>,
    next_id: AtomicU64,
}

impl YunshuFactory {
    pub fn new(dictionary: Option<Arc<Dictionary>>) -> Self {
        Self { dictionary, next_id: AtomicU64::new(1) }
    }
}

#[zbus::interface(name = "org.freedesktop.IBus.Factory")]
impl YunshuFactory {
    async fn create_engine(
        &self,
        engine_name: &str,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<ObjectPath<'static>> {
        tracing::info!(engine_name, "CreateEngine");

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let path = format!("{}/yunshu/{}", ENGINE_PATH_PREFIX, id);
        let object_path = ObjectPath::try_from(path.clone())
            .map_err(|e| fdo::Error::Failed(format!("bad object path: {e}")))?;

        let engine = YunshuEngine::new(self.dictionary.clone(), path);
        connection
            .object_server()
            .at(object_path.clone(), engine)
            .await
            .map_err(|e| fdo::Error::Failed(format!("failed to export engine: {e}")))?;

        tracing::info!(%object_path, "engine exported");
        Ok(object_path)
    }
}
