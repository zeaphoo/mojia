//! DbPool: shared database connection management.
//!
//! Mirrors librime's rime::DbPool.
//!
//! Manages a pool of database connections, providing shared access
//! to multiple database instances across components.

use std::collections::HashMap;

use super::db::Db;
use super::level_db::LevelDb;
use super::user_db::UserDb;

/// A pool of database connections, indexed by name.
#[derive(Debug)]
pub struct DbPool {
    databases: HashMap<String, Box<dyn Db>>,
}

impl DbPool {
    pub fn new() -> Self {
        DbPool {
            databases: HashMap::new(),
        }
    }

    /// Register a database with the pool.
    pub fn register(&mut self, name: &str, db: Box<dyn Db>) {
        self.databases.insert(name.to_string(), db);
    }

    /// Get a reference to a database by name.
    pub fn get(&self, name: &str) -> Option<&dyn Db> {
        self.databases.get(name).map(|b| b.as_ref())
    }

    /// Get a mutable reference to a database by name.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut dyn Db> {
        self.databases
            .get_mut(name)
            .map(|b| -> &mut dyn Db { b.as_mut() })
    }

    /// Check if a database exists in the pool.
    pub fn has(&self, name: &str) -> bool {
        self.databases.contains_key(name)
    }

    /// Get the count of registered databases.
    pub fn len(&self) -> usize {
        self.databases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.databases.is_empty()
    }

    /// Open a user database by name with the given path.
    pub fn open_user_db(&mut self, name: &str, path: &str) -> bool {
        let mut db = UserDb::new(name, path);
        let result = db.open();
        self.databases.insert(name.to_string(), Box::new(db));
        result
    }

    /// Create a new level database at the given path.
    pub fn create_level_db(&mut self, name: &str, path: &str) -> bool {
        let mut db = LevelDb::new(name, path);
        let result = db.create();
        self.databases.insert(name.to_string(), Box::new(db));
        result
    }
}

impl Default for DbPool {
    fn default() -> Self {
        Self::new()
    }
}
