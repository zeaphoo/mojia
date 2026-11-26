//! Dict: user dictionary and database modules.
//!
//! Mirrors librime's src/rime/dict/ directory.

pub mod db;
mod level_db;
mod text_db;
pub mod user_db;
pub mod user_dictionary;
mod corrector;
pub mod reverse_lookup_dictionary;
mod db_utils;
mod db_pool;
mod preset_vocabulary;
mod dictionary;
mod mapped_file;
mod table_db;
mod tsv;
mod user_db_recovery_task;

pub use db::{Db, DbAccessor, DbItem, Sink, Source};
pub use level_db::LevelDb;
pub use text_db::TextDb;
pub use user_db::{UserDb, UserDbValue, UserDbMerger, UserDbImporter, UserDbComponent};
pub use user_dictionary::{UserDictionary, UserDictEntry, UserDictEntryList};
pub use corrector::Corrector;
pub use reverse_lookup_dictionary::ReverseLookupDictionary;
pub use db_utils::{DbMerger, DbImporter, DbDumper, DbValidator};
pub use db_pool::DbPool;
pub use preset_vocabulary::PresetVocabulary;
pub use dictionary::Dictionary;
pub use mapped_file::MappedFile;
pub use table_db::{TableDb, StableDb};
pub use tsv::{TsvReader, TsvWriter, Tsv, TsvParser, TsvFormatter};
pub use user_db_recovery_task::UserDbRecoveryTask;

// ── Module registration ────────────────────────────────────────────────
pub mod dict_module;
pub use dict_module::{dict_initialize, dict_finalize, register_dict_module};
