//! Dict: user dictionary and database modules.
//!
//! Mirrors librime's src/rime/dict/ directory.

mod corrector;
pub mod db;
mod db_pool;
mod db_utils;
mod dictionary;
mod level_db;
mod mapped_file;
mod preset_vocabulary;
pub mod reverse_lookup_dictionary;
mod table_db;
mod text_db;
mod tsv;
pub mod user_db;
mod user_db_recovery_task;
pub mod user_dictionary;

pub use corrector::Corrector;
pub use db::{Db, DbAccessor, DbItem, Sink, Source};
pub use db_pool::DbPool;
pub use db_utils::{DbDumper, DbImporter, DbMerger, DbValidator};
pub use dictionary::Dictionary;
pub use level_db::LevelDb;
pub use mapped_file::MappedFile;
pub use preset_vocabulary::PresetVocabulary;
pub use reverse_lookup_dictionary::ReverseLookupDictionary;
pub use table_db::{StableDb, TableDb};
pub use text_db::TextDb;
pub use tsv::{Tsv, TsvFormatter, TsvParser, TsvReader, TsvWriter};
pub use user_db::{UserDb, UserDbComponent, UserDbImporter, UserDbMerger, UserDbValue};
pub use user_db_recovery_task::UserDbRecoveryTask;
pub use user_dictionary::{UserDictEntry, UserDictEntryList, UserDictionary};

// ── Module registration ────────────────────────────────────────────────
pub mod dict_module;
pub use dict_module::{dict_finalize, dict_initialize, register_dict_module};
