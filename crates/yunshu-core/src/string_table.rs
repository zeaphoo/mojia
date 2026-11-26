//! String table for compact string storage in binary dictionary files.
//!
//! Mirrors librime's `StringTable` which stores strings referenced by
//! integer IDs. Used in the Table's binary format to reduce duplicate
//! string storage (e.g. word text appears once, referenced by ID).

use std::collections::HashMap;

/// A bidirectional string table: strings ↔ integer IDs.
#[derive(Debug, Clone)]
pub struct StringTable {
    strings: Vec<String>,
    ids: HashMap<String, u32>,
}

impl StringTable {
    pub fn new() -> Self {
        StringTable {
            strings: Vec::new(),
            ids: HashMap::new(),
        }
    }

    /// Add a string and return its ID. If already present, returns existing ID.
    pub fn add(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.ids.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.ids.insert(s.to_string(), id);
        id
    }

    /// Look up a string by ID. Returns None if not found.
    pub fn get(&self, id: u32) -> Option<&str> {
        self.strings.get(id as usize).map(|s| s.as_str())
    }

    /// Number of strings in the table.
    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    /// Iterate over all (id, string) pairs.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &str)> {
        self.strings
            .iter()
            .enumerate()
            .map(|(i, s)| (i as u32, s.as_str()))
    }

    /// Get all strings as a slice.
    pub fn strings(&self) -> &[String] {
        &self.strings
    }

    /// Rebuild a string table from an ordered list; IDs are the vector indices.
    pub fn from_strings(strings: Vec<String>) -> Self {
        let ids = strings
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), i as u32))
            .collect();
        StringTable { strings, ids }
    }
}

impl Default for StringTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Builder for creating a string table.
#[derive(Debug, Clone, Default)]
pub struct StringTableBuilder {
    table: StringTable,
}

impl StringTableBuilder {
    pub fn new() -> Self {
        StringTableBuilder {
            table: StringTable::new(),
        }
    }

    pub fn add(&mut self, s: &str) -> u32 {
        self.table.add(s)
    }

    pub fn build(self) -> StringTable {
        self.table
    }
}
