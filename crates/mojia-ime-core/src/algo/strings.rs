//! String utilities.
//!
//! Mirrors librime's `rime/algo/strings.h` and `rime/algo/strings.cc`

/// Split a string by a delimiter.
pub fn split<'a>(s: &'a str, delimiter: char) -> Vec<&'a str> {
    s.split(delimiter).collect()
}

/// Trim whitespace from both ends.
pub fn trim(s: &str) -> String {
    s.trim().to_string()
}

/// Trim left whitespace.
pub fn trim_left(s: &str) -> String {
    s.trim_start().to_string()
}

/// Trim right whitespace.
pub fn trim_right(s: &str) -> String {
    s.trim_end().to_string()
}

/// Check if a string starts with a given prefix.
pub fn starts_with(s: &str, prefix: &str) -> bool {
    s.starts_with(prefix)
}

/// Check if a string ends with a given suffix.
pub fn ends_with(s: &str, suffix: &str) -> bool {
    s.ends_with(suffix)
}

/// Check if a string contains a substring.
pub fn contains(s: &str, substr: &str) -> bool {
    s.contains(substr)
}

/// Replace all occurrences of a pattern.
pub fn replace_all(s: &str, from: &str, to: &str) -> String {
    s.replace(from, to)
}

/// Erase first occurrence of a substring.
pub fn erase_first(s: &mut String, substr: &str) -> bool {
    if let Some(pos) = s.find(substr) {
        s.drain(pos..pos + substr.len());
        true
    } else {
        false
    }
}

/// Erase last occurrence of a substring.
pub fn erase_last(s: &mut String, substr: &str) -> bool {
    if let Some(pos) = s.rfind(substr) {
        s.drain(pos..pos + substr.len());
        true
    } else {
        false
    }
}

/// Convert to lowercase.
pub fn to_lower(s: &str) -> String {
    s.to_lowercase()
}

/// Convert to uppercase.
pub fn to_upper(s: &str) -> String {
    s.to_uppercase()
}

/// Join strings with a separator.
pub fn join(strings: &[&str], separator: &str) -> String {
    strings.join(separator)
}

/// Check if a character is alphanumeric.
pub fn is_alnum(ch: char) -> bool {
    ch.is_alphanumeric()
}

/// Check if a character is alphabetic.
pub fn is_alpha(ch: char) -> bool {
    ch.is_alphabetic()
}

/// Check if a character is a digit.
pub fn is_digit(ch: char) -> bool {
    ch.is_ascii_digit()
}

/// Check if a string is empty.
pub fn is_empty(s: &str) -> bool {
    s.is_empty()
}

/// Compare version strings (e.g., "1.2.3" vs "1.2.10").
pub fn compare_version_string(a: &str, b: &str) -> i32 {
    let parts_a: Vec<&str> = a.split('.').collect();
    let parts_b: Vec<&str> = b.split('.').collect();
    let max_len = parts_a.len().max(parts_b.len());

    for i in 0..max_len {
        let num_a: i32 = parts_a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
        let num_b: i32 = parts_b.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
        if num_a != num_b {
            return num_a - num_b;
        }
    }
    0
}

/// Convert a time_t to a time string.
pub fn time_to_string(t: i64) -> String {
    let secs = if t >= 0 { t as u64 } else { 0 };
    let d = std::time::Duration::from_secs(secs);
    // Use local time approximation from epoch
    let datetime = chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| t.to_string());
    datetime
}
