//! TableDb: table-based database (read-only variant).
//!
//! Mirrors librime's `rime/dict/table_db.h`

use std::path::Path;

use crate::dict::db::Db;
use crate::dict::text_db::TextDb;

/// Table database (writable).
pub struct TableDb {
    inner: TextDb,
}

impl TableDb {
    pub fn new(file_path: &Path, db_name: &str) -> Self {
        let text_db = TextDb::new(db_name, file_path.to_str().unwrap_or(""));
        TableDb { inner: text_db }
    }

    pub fn open(&mut self) -> bool {
        self.inner.open()
    }

    pub fn close(&mut self) {
        // TextDb::close is handled by Sink trait
    }
}

/// Read-only table database.
pub struct StableDb {
    file_path: String,
    db_name: String,
}

impl StableDb {
    pub fn new(file_path: &Path, db_name: &str) -> Self {
        StableDb {
            file_path: file_path.to_string_lossy().to_string(),
            db_name: db_name.to_string(),
        }
    }

    pub fn open(&self) -> bool {
        Path::new(&self.file_path).exists()
    }
}
