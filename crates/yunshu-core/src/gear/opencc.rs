//! OpenCC-compatible text dictionary conversion.
//!
//! Yunshu does not link the C++ OpenCC library. We load the same simple
//! `key<TAB>value...` text dictionaries that rime-ice ships under `opencc/`
//! and perform longest-match conversion. This covers emoji and custom
//! conversion tables; a full `s2t.json` port can use the same loader later.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(unix)]
#[derive(Debug)]
struct SystemOpencc {
    library: *mut libc::c_void,
    instance: *mut libc::c_void,
    convert: unsafe extern "C" fn(*mut libc::c_void, *const libc::c_char, usize) -> *mut libc::c_char,
    free: unsafe extern "C" fn(*mut libc::c_char),
    close: unsafe extern "C" fn(*mut libc::c_void) -> libc::c_int,
}

#[cfg(unix)]
unsafe impl Send for SystemOpencc {}

#[cfg(unix)]
impl SystemOpencc {
    fn open(config: &str) -> Option<Self> {
        use std::ffi::CString;

        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &["libopencc.dylib", "libopencc.1.dylib"]
        } else {
            &["libopencc.so.1", "libopencc.so.1.1", "libopencc.so"]
        };
        let mut library = std::ptr::null_mut();
        for candidate in candidates {
            let Ok(name) = CString::new(*candidate) else {
                continue;
            };
            library = unsafe {
                libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL)
            };
            if !library.is_null() {
                break;
            }
        }
        unsafe {
            if library.is_null() {
                return None;
            }

            macro_rules! sym {
                ($name:literal) => {{
                    let name = CString::new($name).ok()?;
                    let ptr = libc::dlsym(library, name.as_ptr());
                    if ptr.is_null() {
                        libc::dlclose(library);
                        return None;
                    }
                    ptr
                }};
            }

            let open: unsafe extern "C" fn(*const libc::c_char) -> *mut libc::c_void =
                std::mem::transmute(sym!("opencc_open"));
            let convert: unsafe extern "C" fn(
                *mut libc::c_void,
                *const libc::c_char,
                usize,
            ) -> *mut libc::c_char = std::mem::transmute(sym!("opencc_convert_utf8"));
            let free: unsafe extern "C" fn(*mut libc::c_char) =
                std::mem::transmute(sym!("opencc_convert_utf8_free"));
            let close: unsafe extern "C" fn(*mut libc::c_void) -> libc::c_int =
                std::mem::transmute(sym!("opencc_close"));

            let config = CString::new(config).ok()?;
            let mut instance = open(config.as_ptr());
            if instance.is_null() && !config.to_string_lossy().contains('/') {
                // Many distributions keep the JSON configs under
                // /usr/share/opencc rather than in the library search path.
                let fallback = format!("/usr/share/opencc/{}.json", config.to_string_lossy());
                if let Ok(fallback) = CString::new(fallback) {
                    instance = open(fallback.as_ptr());
                }
            }
            if instance.is_null() {
                libc::dlclose(library);
                return None;
            }
            Some(Self {
                library,
                instance,
                convert,
                free,
                close,
            })
        }
    }

    fn convert(&self, text: &str) -> Option<String> {
        let input = CString::new(text).ok()?;
        unsafe {
            let output = (self.convert)(self.instance, input.as_ptr(), usize::MAX);
            if output.is_null() {
                return None;
            }
            let result = CStr::from_ptr(output).to_string_lossy().into_owned();
            (self.free)(output);
            Some(result)
        }
    }
}

#[cfg(unix)]
impl Drop for SystemOpencc {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.instance);
            libc::dlclose(self.library);
        }
    }
}

#[derive(Debug, Default)]
pub struct Opencc {
    /// key → candidate values (first value is the default conversion).
    entries: HashMap<String, Vec<String>>,
    /// Longest key length in chars, for greedy matching.
    max_key_len: usize,
    loaded_files: Vec<PathBuf>,
    /// Optional system libopencc backend (used for s2t/s2tw/... when present).
    #[cfg(unix)]
    system: Option<Mutex<SystemOpencc>>,
}

impl Opencc {
    /// Load a single `.txt` dictionary or every `.txt` in a directory.
    pub fn new(config_path: &Path) -> Self {
        let mut opencc = Opencc::default();
        opencc.load_path(config_path);
        opencc
    }

    /// Load a text dictionary directory plus the system OpenCC conversion
    /// named by `config` (e.g. `s2t`, `s2tw`, `t2s`).
    pub fn with_system(config_path: &Path, config: &str) -> Self {
        let mut opencc = Opencc::new(config_path);
        #[cfg(unix)]
        {
            opencc.system = SystemOpencc::open(config).map(Mutex::new);
        }
        let _ = config;
        opencc
    }

    pub fn is_empty(&self) -> bool {
        if !self.entries.is_empty() {
            return false;
        }
        #[cfg(unix)]
        {
            self.system.is_none()
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    pub fn loaded_files(&self) -> &[PathBuf] {
        &self.loaded_files
    }

    fn load_path(&mut self, path: &Path) {
        if path.is_dir() {
            let Ok(entries) = std::fs::read_dir(path) else {
                return;
            };
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("txt"))
                .collect();
            files.sort();
            for file in files {
                self.load_file(&file);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("txt") {
            self.load_file(path);
        }
    }

    fn load_file(&mut self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let mut loaded = false;
        for line in text.lines() {
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
                continue;
            }
            let Some((key, values)) = line.split_once('\t') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let value = values.trim();
            if value.is_empty() {
                continue;
            }
            let values = vec![value.to_string()];
            let len = key.chars().count();
            self.max_key_len = self.max_key_len.max(len);
            self.entries.insert(key.to_string(), values);
            loaded = true;
        }
        if loaded {
            self.loaded_files.push(path.to_path_buf());
        }
    }

    /// Exact-match conversion variants for a whole word.
    pub fn convert_word(&self, text: &str) -> Vec<String> {
        let mut values = self.entries.get(text).cloned().unwrap_or_default();
        #[cfg(unix)]
        if let Some(system) = &self.system {
            if let Ok(system) = system.lock() {
                if let Some(converted) = system.convert(text) {
                    if converted != text && !values.contains(&converted) {
                        values.push(converted);
                    }
                }
            }
        }
        values
    }

    /// Greedy longest-match conversion for arbitrary text.
    pub fn convert_text(&self, text: &str) -> String {
        #[cfg(unix)]
        let has_system = self.system.is_some();
        #[cfg(not(unix))]
        let has_system = false;

        if text.is_empty() || (self.entries.is_empty() && !has_system) {
            return text.to_string();
        }

        let chars: Vec<char> = text.chars().collect();
        let mut output = String::with_capacity(text.len());
        let mut index = 0;
        while index < chars.len() {
            let max = self.max_key_len.min(chars.len() - index);
            let mut matched = None;
            for length in (1..=max).rev() {
                let key: String = chars[index..index + length].iter().collect();
                if let Some(values) = self.entries.get(&key) {
                    if let Some(value) = values.first() {
                        matched = Some((length, value.clone()));
                        break;
                    }
                }
            }
            match matched {
                Some((length, value)) => {
                    output.push_str(&value);
                    index += length;
                }
                None => {
                    output.push(chars[index]);
                    index += 1;
                }
            }
        }

        #[cfg(unix)]
        if let Some(system) = &self.system {
            if let Ok(system) = system.lock() {
                if let Some(converted) = system.convert(&output) {
                    return converted;
                }
            }
        }
        output
    }

    /// Pick the first conversion variant.
    pub fn random_convert_text(&self, text: &str) -> String {
        self.convert_text(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_text_dictionary_and_converts() {
        let dir = std::env::temp_dir().join(format!("yunshu-opencc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("emoji.txt"),
            "# comment\n笑\t笑 😄\n大笑\t大笑 😆\n",
        )
        .unwrap();

        let opencc = Opencc::new(&dir);
        assert!(!opencc.is_empty());
        assert_eq!(opencc.convert_text("大笑"), "大笑 😆");
        assert_eq!(opencc.convert_text("无"), "无");
        assert_eq!(opencc.convert_word("笑"), vec!["笑 😄"]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
