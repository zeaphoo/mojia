//! Db: key-value database trait.
//!
//! Mirrors librime's rime::db module.
//!
//! Provides the core Db trait and related types for all database
//! implementations (LevelDb, TextDb, UserDb).

use std::collections::HashMap;

/// A key-value pair in the database.
#[derive(Debug, Clone)]
pub struct DbItem {
    pub key: String,
    pub value: String,
}

/// Trait for database accessors that can iterate over key-value pairs.
pub trait DbAccessor {
    fn reset(&mut self);
    fn next(&mut self) -> Option<DbItem>;
}

/// Sink trait: write key-value data.
pub trait Sink {
    fn put(&mut self, key: &str, value: &str) -> bool;
    fn delete(&mut self, key: &str) -> bool;
    fn close(&mut self) -> bool;
    fn flush(&mut self) -> bool;
}

/// Source trait: read key-value data.
pub trait Source {
    fn get(&self, key: &str) -> Option<String>;
    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

/// Core Db trait combining Sink and Source with lifecycle management.
pub trait Db: Sink + Source + std::fmt::Debug {
    fn exists(&self) -> bool;
    fn open(&mut self) -> bool;
    fn initialize(&mut self) -> bool;
    fn create(&mut self) -> bool;
    fn loaded(&self) -> bool;
    fn name(&self) -> &str;
    fn path(&self) -> &str;
}

/// An in-memory database for testing and fallback.
#[derive(Debug, Clone)]
pub struct InMemoryDb {
    name: String,
    data: HashMap<String, String>,
    loaded: bool,
}

impl InMemoryDb {
    pub fn new(name: &str) -> Self {
        InMemoryDb {
            name: name.to_string(),
            data: HashMap::new(),
            loaded: false,
        }
    }
}

impl Sink for InMemoryDb {
    fn put(&mut self, key: &str, value: &str) -> bool {
        self.data.insert(key.to_string(), value.to_string());
        true
    }

    fn delete(&mut self, key: &str) -> bool {
        self.data.remove(key).is_some()
    }

    fn close(&mut self) -> bool {
        true
    }
    fn flush(&mut self) -> bool {
        true
    }
}

impl Source for InMemoryDb {
    fn get(&self, key: &str) -> Option<String> {
        self.data.get(key).cloned()
    }
}

impl Db for InMemoryDb {
    fn exists(&self) -> bool {
        true
    }
    fn open(&mut self) -> bool {
        self.loaded = true;
        true
    }
    fn initialize(&mut self) -> bool {
        true
    }
    fn create(&mut self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        self.loaded
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn path(&self) -> &str {
        ""
    }
}
