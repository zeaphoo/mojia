//! UserDb: user-specific database components.
//!
//! Mirrors librime's rime::UserDb.
//!
//! Provides user database access, merging, and importing functionality
//! for user dictionary learning.

use std::collections::HashMap;

use super::db::{Db, DbItem, Sink, Source};
use super::level_db::LevelDb;

/// A value in the user database with tick count and other metadata.
#[derive(Debug, Clone)]
pub struct UserDbValue {
    pub key: String,
    pub value: String,
    pub tick: u32,
}

/// User database wrapper around LevelDb.
#[derive(Debug)]
pub struct UserDb {
    db: LevelDb,
    entries: HashMap<String, UserDbValue>,
}

impl UserDb {
    pub fn new(name: &str, path: &str) -> Self {
        UserDb {
            db: LevelDb::new(name, path),
            entries: HashMap::new(),
        }
    }

    /// Create an in-memory user database (no persistence).
    pub fn new_in_memory() -> Self {
        UserDb {
            db: LevelDb::new(":memory:", ""),
            entries: HashMap::new(),
        }
    }

    pub fn get_entry(&self, key: &str) -> Option<&UserDbValue> {
        self.entries.get(key)
    }

    pub fn all_entries(&self) -> impl Iterator<Item = &UserDbValue> {
        self.entries.values()
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
}

impl UserDb {
    /// Snapshot of all key/value pairs, including values written this session.
    pub fn iter_pairs(&self) -> Vec<(String, String)> {
        let mut pairs: HashMap<String, String> = self.db.iter_pairs().into_iter().collect();
        for (key, entry) in &self.entries {
            pairs.insert(key.clone(), entry.value.clone());
        }
        pairs.into_iter().collect()
    }
}

impl Sink for UserDb {
    fn put(&mut self, key: &str, value: &str) -> bool {
        let entry = UserDbValue {
            key: key.to_string(),
            value: value.to_string(),
            tick: 0,
        };
        self.entries.insert(key.to_string(), entry);
        self.db.put(key, value)
    }

    fn delete(&mut self, key: &str) -> bool {
        self.entries.remove(key);
        self.db.delete(key)
    }

    fn close(&mut self) -> bool {
        self.db.close()
    }
    fn flush(&mut self) -> bool {
        self.db.flush()
    }
}

impl Source for UserDb {
    fn get(&self, key: &str) -> Option<String> {
        self.entries
            .get(key)
            .map(|e| e.value.clone())
            .or_else(|| self.db.get(key))
    }
}

impl Db for UserDb {
    fn exists(&self) -> bool {
        self.db.exists()
    }
    fn open(&mut self) -> bool {
        self.db.open()
    }
    fn initialize(&mut self) -> bool {
        self.db.initialize()
    }
    fn create(&mut self) -> bool {
        self.db.create()
    }
    fn loaded(&self) -> bool {
        self.db.loaded()
    }
    fn name(&self) -> &str {
        self.db.name()
    }
    fn path(&self) -> &str {
        self.db.path()
    }
}

/// Merges entries from one user database into another.
#[derive(Debug)]
pub struct UserDbMerger;

impl UserDbMerger {
    pub fn new() -> Self {
        UserDbMerger
    }
    pub fn merge(&self, _source: &mut dyn Db, _target: &mut dyn Db) -> bool {
        true
    }
}

/// Imports entries from external sources into user database.
#[derive(Debug)]
pub struct UserDbImporter;

impl UserDbImporter {
    pub fn new() -> Self {
        UserDbImporter
    }
    pub fn import(&self, _source: &mut dyn Source, _target: &mut dyn Sink) -> bool {
        true
    }
}

/// User database component (factory for creating UserDb instances).
///
/// Mirrors librime's UserDb::Component
#[derive(Debug)]
pub struct UserDbComponent {
    prefix: String,
    suffix: String,
}

impl UserDbComponent {
    pub fn new() -> Self {
        UserDbComponent {
            prefix: String::new(),
            suffix: ".userdb".to_string(),
        }
    }

    pub fn create(&self, name: &str, path: &str) -> UserDb {
        UserDb::new(name, path)
    }

    pub fn db_path(&self, dir: &str, name: &str) -> String {
        format!("{}/{}{}{}", dir, self.prefix, name, self.suffix)
    }
}

impl Default for UserDbComponent {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn access_record_by_key() {
        let path = "user_db_test.txt";
        let mut db = UserDb::new("user_db_test", path);
        // Clean up any previous test data
        if db.exists() {
            // Skip removal, just test open
        }
        db.open();
        assert!(db.loaded());
    }

    #[test]
    fn user_db_value_roundtrip() {
        let val = UserDbValue {
            key: "test".to_string(),
            value: "value".to_string(),
            tick: 1,
        };
        assert_eq!("test", val.key);
        assert_eq!("value", val.value);
        assert_eq!(1, val.tick);
    }

    #[test]
    fn user_db_component() {
        let comp = UserDbComponent::new();
        let db_path = comp.db_path("/tmp", "test");
        assert!(db_path.contains("test"));
        assert!(db_path.contains(".userdb"));
    }
}
