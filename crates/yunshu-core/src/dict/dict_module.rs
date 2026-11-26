//! Dict module: registers dict-related components (db types, dictionaries).
//!
//! Mirrors librime's `rime/dict/dict_module.cc`.

use crate::registry::Registry;

/// Initialize dict components.
pub fn dict_initialize() {
    log::info!("registering dict components.");

    // Dict components in the Rust implementation are registered
    // directly via the Registry as needed. The user_db, dictionary,
    // reverse_lookup_dictionary, etc. are standalone types.
    //
    // In 1:1 mapping with librime, these would be registered as:
    // - tabledb → TableDb
    // - stabledb → StableDb
    // - plain_userdb → TextDb
    // - userdb → LevelDb
    // - corrector → Corrector
    // - dictionary → Dictionary
    // - reverse_lookup_dictionary → ReverseLookupDictionary
    // - user_dictionary → UserDictionary
    // - userdb_recovery_task → UserDbRecoveryTask

    // These are available as standalone types:
    // use crate::dict::{TableDb, StableDb, TextDb, LevelDb, Corrector,
    //                   Dictionary, ReverseLookupDictionary, UserDictionary,
    //                   UserDbRecoveryTask};
}

/// Finalize dict.
pub fn dict_finalize() {}

/// Register the dict module with ModuleManager.
pub fn register_dict_module() {
    use crate::module::{register_module, RimeModule};

    register_module(
        "dict",
        RimeModule {
            module_name: "dict".to_string(),
            initialize: Some(dict_initialize),
            finalize: Some(dict_finalize),
            get_api: None,
        },
    );
}
