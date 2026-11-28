//! `org.freedesktop.IBus.Factory` and the `org.freedesktop.IBus.Service`
//! interface shared with the engine object.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use yunshu_config::Config;

use yunshu_core::dict::user_dictionary::UserDictionary;
use yunshu_core::DictionarySet;
use zbus::zvariant::ObjectPath;
use zbus::{fdo, Connection};

use super::engine::YunshuEngine;
use super::service::ServiceIface;
use super::ENGINE_INTERFACES;

const ENGINE_PATH_PREFIX: &str = "/org/freedesktop/IBus/Engine";

pub struct YunshuFactory {
    dictionaries: Option<Arc<DictionarySet>>,
    /// Learned dictionary shared by every input context of the process.
    user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>,
    personal_grammar: Option<yunshu_core::gear::SharedPersonalGrammar>,
    config: Arc<Mutex<Config>>,
    next_id: AtomicU64,
}

impl YunshuFactory {
    pub fn new(
        dictionaries: Option<Arc<DictionarySet>>,
        user_dict: Option<Arc<std::sync::RwLock<UserDictionary>>>,
        personal_grammar: Option<yunshu_core::gear::SharedPersonalGrammar>,
        config: Arc<Mutex<Config>>,
    ) -> Self {
        Self {
            dictionaries,
            user_dict,
            personal_grammar,
            config,
            next_id: AtomicU64::new(1),
        }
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

        let engine = YunshuEngine::new(
            self.dictionaries.clone(),
            self.user_dict.clone(),
            self.personal_grammar.clone(),
            Arc::clone(&self.config),
        );
        connection
            .object_server()
            .at(object_path.clone(), engine)
            .await
            .map_err(|e| fdo::Error::Failed(format!("failed to export engine: {e}")))?;

        // The engine object also carries org.freedesktop.IBus.Service, which
        // ibus-daemon calls when the input context is gone.
        connection
            .object_server()
            .at(
                object_path.clone(),
                ServiceIface::new(object_path.as_str().to_owned(), ENGINE_INTERFACES),
            )
            .await
            .map_err(|e| fdo::Error::Failed(format!("failed to export service: {e}")))?;

        tracing::info!(%object_path, "engine exported");
        Ok(object_path)
    }
}
