//! MappedFile: memory-mapped file I/O.
//!
//! Mirrors librime's `rime/dict/mapped_file.h`

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

/// A simple memory-mapped file wrapper.
///
/// In librime this uses platform-specific mmap. In Rust we use a simpler
/// approach with file read/write for portability.
#[derive(Debug)]
pub struct MappedFile {
    data: Vec<u8>,
    path: Option<String>,
}

impl MappedFile {
    /// Create a new mapped file.
    pub fn new() -> Self {
        MappedFile {
            data: Vec::new(),
            path: None,
        }
    }

    /// Open an existing file and read its contents.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let mut file = File::open(path)?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok(MappedFile {
            data,
            path: Some(path.to_string_lossy().to_string()),
        })
    }

    /// Create a new file with specified size.
    pub fn create(path: &Path, size: usize) -> std::io::Result<Self> {
        let data = vec![0u8; size];
        let mut file = File::create(path)?;
        file.write_all(&data)?;
        Ok(MappedFile {
            data,
            path: Some(path.to_string_lossy().to_string()),
        })
    }

    /// Get the data as a byte slice.
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Get the data as a mutable byte slice.
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Get the size of the mapped file.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Check if the file is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Flush changes to disk.
    pub fn flush(&self) -> std::io::Result<()> {
        if let Some(path) = &self.path {
            let mut file = File::create(path)?;
            file.write_all(&self.data)?;
        }
        Ok(())
    }

    /// Close and flush.
    pub fn close(&self) -> std::io::Result<()> {
        self.flush()
    }

    /// Check if the file exists on disk.
    pub fn file_exists(path: &Path) -> bool {
        path.exists()
    }

    /// Remove the file.
    pub fn remove(path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
}

impl Default for MappedFile {
    fn default() -> Self {
        Self::new()
    }
}
