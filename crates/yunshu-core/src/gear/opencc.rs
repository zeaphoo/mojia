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

            let config = match CString::new(config) {
                Ok(config) => config,
                Err(_) => {
                    libc::dlclose(library);
                    return None;
                }
            };
            // libopencc reports failure as `(opencc_t)-1`, not NULL.
            let invalid = usize::MAX as *mut libc::c_void;
            let mut instance = open(config.as_ptr());
            let failed = |instance: *mut libc::c_void| instance.is_null() || instance == invalid;
            if failed(instance) && !config.to_string_lossy().contains('/') {
                // Many distributions keep the JSON configs under
                // /usr/share/opencc rather than in the library search path.
                let fallback = format!("/usr/share/opencc/{}.json", config.to_string_lossy());
                if let Ok(fallback) = CString::new(fallback) {
                    instance = open(fallback.as_ptr());
                }
            }
            if failed(instance) {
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
        opencc.load_all_txt(config_path);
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

    /// Load the dictionary set named by an OpenCC preset.
    ///
    /// rime selects conversion tables per filter instance, e.g.
    /// `opencc_config: emoji.json` for emoji and `s2t.json` for
    /// traditionalization. A preset is resolved in this order:
    ///
    /// 1. `<dir>/<preset>.json` (or the preset given with its `.json`
    ///    suffix): load exactly the `"file"` entries it lists. This is how
    ///    `emoji.json` pulls in `emoji.txt` + `others.txt`;
    /// 2. `<dir>/<preset>.txt`: load that single table;
    /// 3. anything else (usually `s2t`, `t2s`, ...) is a libopencc
    ///    conversion name: use the system library when available.
    ///
    /// Unknown names therefore degrade to the system conversion instead of
    /// silently merging every `.txt` in the directory into one table.
    pub fn for_preset(dir: &Path, preset: &str) -> Self {
        let preset = preset.trim();
        let stem = preset.strip_suffix(".json").unwrap_or(preset);

        let mut opencc = Opencc::default();
        let json = dir.join(format!("{stem}.json"));
        if json.is_file() {
            for file in Self::preset_files(&json) {
                opencc.load_file(&dir.join(file));
            }
            return opencc;
        }

        let txt = dir.join(format!("{stem}.txt"));
        if txt.is_file() {
            opencc.load_file(&txt);
            return opencc;
        }

        let name = if preset.is_empty() { "s2t" } else { preset };
        #[cfg(unix)]
        {
            opencc.system = SystemOpencc::open(name).map(Mutex::new);
            if opencc.system.is_none() {
                log::warn!(
                    "no OpenCC data for preset {:?} in {}; conversion is disabled",
                    name,
                    dir.display()
                );
            }
        }
        #[cfg(not(unix))]
        let _ = (name, dir);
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

    fn load_all_txt(&mut self, path: &Path) {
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
            // rime's text dictionaries separate alternatives with spaces
            // (`你好<TAB>你好 👋` means the original plus the emoji), which is
            // why a converted candidate never swallows its source.
            let values: Vec<String> = values.split_whitespace().map(str::to_string).collect();
            if values.is_empty() {
                continue;
            }
            let len = key.chars().count();
            self.max_key_len = self.max_key_len.max(len);
            self.entries.insert(key.to_string(), values);
            loaded = true;
        }
        if loaded {
            self.loaded_files.push(path.to_path_buf());
        }
    }

    /// Parse the `"file": "..."` entries of an OpenCC preset.
    ///
    /// Presets are flat JSON documents generated by OpenCC, so a full JSON
    /// parser would be overkill: scan for the `file` key and take the string
    /// that follows it. Duplicated entries (`emoji.json` lists `emoji.txt`
    /// twice) are removed while keeping declaration order.
    fn preset_files(path: &Path) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let mut files = Vec::new();
        let mut rest = text.as_str();
        while let Some(pos) = rest.find("\"file\"") {
            rest = &rest[pos + 6..];
            let Some(colon) = rest.find(':') else { break };
            rest = &rest[colon + 1..];
            let Some(start) = rest.find('"') else { break };
            rest = &rest[start + 1..];
            let Some(end) = rest.find('"') else { break };
            let file = rest[..end].trim().to_string();
            rest = &rest[end + 1..];
            if !file.is_empty() && !files.contains(&file) {
                files.push(file);
            }
        }
        files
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
    ///
    /// Uses each key's first alternative, which for script conversion tables
    /// (`s2t`, `t2s`) is the only one.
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
        // Alternatives are space-separated; convert_text uses the first one.
        assert_eq!(opencc.convert_text("大笑"), "大笑");
        assert_eq!(opencc.convert_word("笑"), vec!["笑", "😄"]);
        assert_eq!(opencc.convert_text("无"), "无");
        assert_eq!(opencc.convert_word("大笑"), vec!["大笑", "😆"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_loads_only_the_tables_it_lists() {
        let dir = std::env::temp_dir().join(format!("yunshu-opencc-preset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("emoji.txt"), "笑\t笑 😄\n").unwrap();
        std::fs::write(dir.join("others.txt"), "一月\t一月 Jan.\n").unwrap();
        std::fs::write(
            dir.join("emoji.json"),
            r#"{
  "name": "Chinese to Emoji",
  "conversion_chain": [
    { "dict": { "type": "group", "dicts": [
      { "type": "text", "file": "emoji.txt" },
      { "type": "text", "file": "others.txt" },
      { "type": "text", "file": "emoji.txt" }
    ] } }
  ]
}
"#,
        )
        .unwrap();

        let emoji = Opencc::for_preset(&dir, "emoji");
        assert_eq!(emoji.loaded_files().len(), 2, "duplicates are dropped");
        assert_eq!(emoji.convert_word("笑"), vec!["笑", "😄"]);

        // A preset that names neither a json nor a txt is a libopencc
        // conversion, not "merge every table in the directory".
        let unknown = Opencc::for_preset(&dir, "no_such_preset");
        assert!(unknown.loaded_files().is_empty());
        assert!(unknown.convert_word("一月").is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
