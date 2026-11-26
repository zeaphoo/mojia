//! Dictionary: high-level combined Prism + Table query interface.
//!
//! Mirrors librime's `rime/dict/dictionary.h` and `rime/dict/dictionary.cc`

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::dict_settings::DictSettings;
use crate::prism::Prism;
use crate::table::Table;
use crate::vocabulary::{DictEntryCollector, DictEntryIterator, Vocabulary};
use crate::dict_entry::{DictEntry, DictEntryList};
use crate::syllable_graph::SyllableGraph;
use crate::syllable_id::Code;

/// High-level Dictionary combining Prism + Table(s).
///
/// This is the runtime query interface used by translators.
#[derive(Debug, Clone)]
pub struct Dictionary {
    name: String,
    prism: Prism,
    tables: Vec<Table>,
    settings: DictSettings,
}

impl Dictionary {
    /// Create a new dictionary.
    pub fn new(name: &str, prism: Prism, table: Table) -> Self {
        Dictionary {
            name: name.to_string(),
            prism,
            tables: vec![table],
            settings: DictSettings::default(),
        }
    }

    /// Create with multiple tables.
    pub fn with_tables(name: &str, prism: Prism, tables: Vec<Table>) -> Self {
        Dictionary {
            name: name.to_string(),
            prism,
            tables,
            settings: DictSettings::default(),
        }
    }

    /// Set dictionary settings.
    pub fn with_settings(mut self, settings: DictSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Get the dictionary name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Get the prism.
    pub fn prism(&self) -> &Prism {
        &self.prism
    }

    /// Get the tables.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// Look up entries matching a syllable graph.
    pub fn lookup(
        &self,
        _graph: &SyllableGraph,
        _start_pos: usize,
    ) -> DictEntryCollector {
        // Simplified: return empty collector
        // In a full implementation this would use the prism + syllabifier
        BTreeMap::new()
    }

    /// Look up a single code (syllable ID).
    pub fn lookup_code(&self, _code: &Code) -> DictEntryList {
        DictEntryList::new()
    }

    /// Reverse lookup: get codes for text.
    pub fn reverse_lookup(&self, _text: &str) -> Vec<Code> {
        Vec::new()
    }
}
