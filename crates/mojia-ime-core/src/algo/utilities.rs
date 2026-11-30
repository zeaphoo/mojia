//! Utilities: version comparison and checksum computation.
//!
//! Mirrors librime's rime::algo::CompareVersionString and ChecksumComputer.

use std::path::Path;

/// Compare two dot-separated version strings numerically.
///
/// Returns -1 if x < y, 0 if x == y, 1 if x > y.
pub fn compare_version_string(x: &str, y: &str) -> i32 {
    let x_parts: Vec<&str> = x.split('.').collect();
    let y_parts: Vec<&str> = y.split('.').collect();

    let max_len = x_parts.len().max(y_parts.len());
    for i in 0..max_len {
        let x_val: i32 = x_parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
        let y_val: i32 = y_parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
        if x_val < y_val {
            return -1;
        }
        if x_val > y_val {
            return 1;
        }
    }
    0
}

/// Compute CRC-32 checksum for a file.
pub fn file_checksum(path: &Path) -> Option<u32> {
    use std::fs::File;
    use std::io::Read;

    let mut file = File::open(path).ok()?;
    let mut crc = crc32fast::Hasher::new();
    let mut buffer = [0u8; 65536]; // 64KB buffer
    loop {
        let n = file.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        crc.update(&buffer[..n]);
    }
    Some(crc.finalize())
}

/// Compute CRC-32 checksum for data in memory.
pub fn data_checksum(data: &[u8]) -> u32 {
    let mut crc = crc32fast::Hasher::new();
    crc.update(data);
    crc.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compare_version_equal() {
        assert_eq!(compare_version_string("1.2.3", "1.2.3"), 0);
    }

    #[test]
    fn test_compare_version_less() {
        assert_eq!(compare_version_string("1.2.3", "1.10.0"), -1);
    }

    #[test]
    fn test_compare_version_greater() {
        assert_eq!(compare_version_string("2.0.0", "1.9.9"), 1);
    }

    #[test]
    fn test_compare_version_different_lengths() {
        assert_eq!(compare_version_string("1.2", "1.2.0"), 0);
    }

    #[test]
    fn test_data_checksum() {
        let cksum = data_checksum(b"hello");
        assert_ne!(cksum, 0);
    }
}
