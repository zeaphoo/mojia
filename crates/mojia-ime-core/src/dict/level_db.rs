//! LevelDb: file-backed key-value store.
//!
//! Mirrors librime's rime::LevelDb.
//!
//! Simple file-based key-value database using a flat file format.
//! Each line is "key\tvalue", one per line. Supports open, read, write.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use super::db::{Db, DbAccessor, DbItem, Sink, Source};

#[derive(Debug, Clone)]
pub struct LevelDb {
    name: String,
    path: PathBuf,
    data: HashMap<String, String>,
    loaded: bool,
    modified: bool,
}

impl LevelDb {
    pub fn new(name: &str, path: &str) -> Self {
        LevelDb {
            name: name.to_string(),
            path: PathBuf::from(path),
            data: HashMap::new(),
            loaded: false,
            modified: false,
        }
    }

    /// Read the database file from disk.
    fn read_from_disk(&mut self) -> bool {
        if !self.path.exists() {
            self.loaded = true;
            return true;
        }
        match fs::read_to_string(&self.path) {
            Ok(content) => {
                self.data.clear();
                for line in content.lines() {
                    if let Some((key, value)) = line.split_once('\t') {
                        self.data.insert(key.to_string(), value.to_string());
                    }
                }
                self.loaded = true;
                true
            }
            Err(_) => false,
        }
    }

    /// Write the database file to disk.
    fn write_to_disk(&self) -> bool {
        let mut content = String::new();
        for (key, value) in &self.data {
            content.push_str(key);
            content.push('\t');
            content.push_str(value);
            content.push('\n');
        }
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&self.path, content).is_ok()
    }
}

impl LevelDb {
    /// Snapshot of all key/value pairs (used by user dictionary loading).
    pub fn iter_pairs(&self) -> Vec<(String, String)> {
        self.data
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }
}

impl Sink for LevelDb {
    fn put(&mut self, key: &str, value: &str) -> bool {
        self.data.insert(key.to_string(), value.to_string());
        self.modified = true;
        true
    }

    fn delete(&mut self, key: &str) -> bool {
        self.data.remove(key).is_some()
    }

    fn close(&mut self) -> bool {
        if self.modified {
            self.write_to_disk()
        } else {
            true
        }
    }

    fn flush(&mut self) -> bool {
        if self.modified {
            self.write_to_disk()
        } else {
            true
        }
    }
}

impl Source for LevelDb {
    fn get(&self, key: &str) -> Option<String> {
        self.data.get(key).cloned()
    }
}

impl Db for LevelDb {
    fn exists(&self) -> bool {
        self.path.exists()
    }
    fn open(&mut self) -> bool {
        self.read_from_disk()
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
        self.path.to_str().unwrap_or("")
    }
}
