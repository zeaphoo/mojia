//! TextDb: text-file based database for snapshots.
//!
//! Mirrors librime's rime::TextDb.
//!
//! Reads/writes databases in a human-readable text format.
//! Supports reading from text files and exporting to text snapshots.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use super::db::{Db, DbItem, Sink, Source};

#[derive(Debug, Clone)]
pub struct TextDb {
    name: String,
    path: PathBuf,
    data: HashMap<String, String>,
    loaded: bool,
}

impl TextDb {
    pub fn new(name: &str, path: &str) -> Self {
        TextDb {
            name: name.to_string(),
            path: PathBuf::from(path),
            data: HashMap::new(),
            loaded: false,
        }
    }

    /// Load from text file format (tab-separated, one per line).
    fn load_from_file(&mut self) -> bool {
        if !self.path.exists() {
            self.loaded = true;
            return true;
        }
        match fs::read_to_string(&self.path) {
            Ok(content) => {
                for line in content.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if let Some((key, value)) = line.split_once('\t') {
                        self.data.insert(key.to_string(), value.to_string());
                    } else if let Some((key, value)) = line.split_once(" = ") {
                        self.data.insert(key.to_string(), value.to_string());
                    }
                }
                self.loaded = true;
                true
            }
            Err(_) => false,
        }
    }

    /// Export data to a snapshot file.
    pub fn export_snapshot(&self, path: &str) -> bool {
        let mut content = String::new();
        for (key, value) in &self.data {
            content.push_str(key);
            content.push_str(" = ");
            content.push_str(value);
            content.push('\n');
        }
        fs::write(path, content).is_ok()
    }
}

impl Sink for TextDb {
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

impl Source for TextDb {
    fn get(&self, key: &str) -> Option<String> {
        self.data.get(key).cloned()
    }
}

impl Db for TextDb {
    fn exists(&self) -> bool {
        self.path.exists()
    }
    fn open(&mut self) -> bool {
        self.load_from_file()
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
