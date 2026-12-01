//! Punctuation and symbol tables.
//!
//! rime keeps punctuation in data files, not in code: `punctuation.yaml` for
//! the half/full shape keys and `symbols_v.yaml` for the symbol pickers
//! (`vfh` → © ® ℗ …, `vbd` → 、。 …). A schema references them from its
//! `punctuator:` section. Mojia reads the same files from its data directory
//! and falls back to the mappings rime-ice ships in its `default.yaml`, so a
//! fresh install behaves like rime without importing anything.
//!
//! The value forms are rime's:
//!
//! ```yaml
//! half_shape:
//!   ',' : '，'                        # commit directly
//!   '/' : [ '、', '/', '／' ]          # candidates (alternating)
//!   '''' : { pair: [ '‘', '’' ] }      # open/close pair
//! symbols:
//!   'vfh': [ ©, ®, ℗ ]
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use crate::config::config_types::{ConfigItem, ConfigList, ConfigMap, ConfigValue};

/// One punctuation definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Punctuation {
    /// Commit this text straight away (`'，'`, `{ commit: '，' }`).
    Commit(String),
    /// A list of candidates; the first is committed by space, and pressing the
    /// key again cycles through the rest.
    Alternate(Vec<String>),
    /// Alternating open/close pair (`'` → ‘ then ’).
    Pair(String, String),
}

impl Punctuation {
    /// Convert to the config value form the punctuator expects.
    pub fn to_config_item(&self) -> ConfigItem {
        match self {
            Punctuation::Commit(text) => ConfigItem::Scalar(ConfigValue::from_str(text)),
            Punctuation::Alternate(items) => {
                let mut list = ConfigList::new();
                for item in items {
                    list.append(ConfigItem::Scalar(ConfigValue::from_str(item)));
                }
                ConfigItem::List(list)
            }
            Punctuation::Pair(open, close) => {
                let mut list = ConfigList::new();
                list.append(ConfigItem::Scalar(ConfigValue::from_str(open)));
                list.append(ConfigItem::Scalar(ConfigValue::from_str(close)));
                let mut map = ConfigMap::new();
                map.set("pair", ConfigItem::List(list));
                ConfigItem::Map(map)
            }
        }
    }
}

/// Punctuation and symbol tables, loaded once per process.
#[derive(Debug, Clone, Default)]
pub struct PunctTable {
    pub half_shape: BTreeMap<String, Punctuation>,
    pub full_shape: BTreeMap<String, Punctuation>,
    /// Symbol picker triggers: `vfh` → `[©, ®, …]`.
    pub symbols: BTreeMap<String, Vec<String>>,
}

impl PunctTable {
    /// The mappings rime-ice ships in `default.yaml`.
    ///
    /// Half shape commits everything directly (rime-ice's choice: "标点符号全部
    /// 直接上屏"); full shape keeps rime's built-in lists.
    pub fn builtin() -> Self {
        PunctTable {
            half_shape: builtin_half_shape(),
            full_shape: builtin_full_shape(),
            symbols: BTreeMap::new(),
        }
    }

    /// Load `punctuation.yaml` and `symbols_v.yaml` from `dir`, on top of the
    /// built-in mappings. Missing files are not an error.
    pub fn load(dir: &Path) -> Self {
        let mut table = Self::builtin();
        table.load_punctuation_file(&dir.join("punctuation.yaml"));
        table.load_symbols_file(&dir.join("symbols_v.yaml"));
        // rime-ice keeps its own copy at the top level of the data directory.
        table.load_symbols_file(&dir.join("symbols.yaml"));
        table
    }

    pub fn shape(&self, full_shape: bool) -> &BTreeMap<String, Punctuation> {
        if full_shape {
            &self.full_shape
        } else {
            &self.half_shape
        }
    }

    /// Whether `ch` is a key this table punctuates (in either shape). Used to
    /// tell punctuation (the frontend's job) from literal input.
    pub fn contains_key(&self, ch: char) -> bool {
        let key = ch.to_string();
        self.half_shape.contains_key(&key) || self.full_shape.contains_key(&key)
    }

    /// Candidates for a symbol trigger such as `vfh`.
    pub fn symbol_candidates(&self, trigger: &str) -> Option<&[String]> {
        self.symbols.get(trigger).map(Vec::as_slice)
    }

    pub fn has_symbols(&self) -> bool {
        !self.symbols.is_empty()
    }

    fn load_punctuation_file(&mut self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
            log::warn!("cannot parse punctuation data in {}", path.display());
            return;
        };
        for (section, target) in [
            ("half_shape", &mut self.half_shape),
            ("full_shape", &mut self.full_shape),
        ] {
            let Some(map) = value.get(section).and_then(serde_yaml::Value::as_mapping) else {
                continue;
            };
            for (key, definition) in map {
                let Some(key) = key.as_str() else { continue };
                if let Some(punctuation) = parse_definition(definition) {
                    target.insert(key.to_string(), punctuation);
                }
            }
        }
    }

    fn load_symbols_file(&mut self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
            log::warn!("cannot parse symbol data in {}", path.display());
            return;
        };
        let Some(symbols) = value.get("symbols").and_then(serde_yaml::Value::as_mapping) else {
            return;
        };
        for (trigger, candidates) in symbols {
            let Some(trigger) = trigger.as_str() else {
                continue;
            };
            let Some(list) = candidates.as_sequence() else {
                continue;
            };
            let items: Vec<String> = list
                .iter()
                .filter_map(serde_yaml::Value::as_str)
                .map(str::to_string)
                .collect();
            if !items.is_empty() {
                self.symbols.insert(trigger.to_string(), items);
            }
        }
    }
}

fn parse_definition(value: &serde_yaml::Value) -> Option<Punctuation> {
    if let Some(text) = value.as_str() {
        return Some(Punctuation::Commit(text.to_string()));
    }
    if let Some(list) = value.as_sequence() {
        let items: Vec<String> = list
            .iter()
            .filter_map(serde_yaml::Value::as_str)
            .map(str::to_string)
            .collect();
        if items.is_empty() {
            return None;
        }
        return Some(Punctuation::Alternate(items));
    }
    let map = value.as_mapping()?;
    if let Some(commit) = map
        .get(serde_yaml::Value::String("commit".into()))
        .and_then(serde_yaml::Value::as_str)
    {
        return Some(Punctuation::Commit(commit.to_string()));
    }
    if let Some(pair) = map
        .get(serde_yaml::Value::String("pair".into()))
        .and_then(serde_yaml::Value::as_sequence)
    {
        let open = pair.first().and_then(serde_yaml::Value::as_str)?;
        let close = pair.get(1).and_then(serde_yaml::Value::as_str)?;
        return Some(Punctuation::Pair(open.to_string(), close.to_string()));
    }
    None
}

fn builtin_half_shape() -> BTreeMap<String, Punctuation> {
    let pairs: &[(&str, &str)] = &[
        (",", "，"),
        (".", "。"),
        ("<", "《"),
        (">", "》"),
        ("/", "/"),
        ("?", "？"),
        (";", "；"),
        (":", "："),
        ("\\", "、"),
        ("|", "|"),
        ("`", "·"),
        ("~", "~"),
        ("!", "！"),
        ("@", "@"),
        ("#", "#"),
        ("%", "%"),
        ("$", "¥"),
        ("^", "……"),
        ("&", "&"),
        ("*", "*"),
        ("(", "（"),
        (")", "）"),
        ("-", "-"),
        ("_", "——"),
        ("+", "+"),
        ("=", "="),
        ("[", "【"),
        ("]", "】"),
        ("{", "「"),
        ("}", "」"),
    ];
    let mut map: BTreeMap<String, Punctuation> = pairs
        .iter()
        .map(|(key, text)| (key.to_string(), Punctuation::Commit(text.to_string())))
        .collect();
    map.insert(
        "'".to_string(),
        Punctuation::Pair("‘".to_string(), "’".to_string()),
    );
    map.insert(
        "\"".to_string(),
        Punctuation::Pair("“".to_string(), "”".to_string()),
    );
    map
}

fn builtin_full_shape() -> BTreeMap<String, Punctuation> {
    let commits: &[(&str, &str)] = &[
        (" ", "　"),
        (",", "，"),
        (".", "。"),
        ("?", "？"),
        (";", "；"),
        (":", "："),
        ("`", "｀"),
        ("~", "～"),
        ("!", "！"),
        ("^", "……"),
        ("&", "＆"),
        ("(", "（"),
        (")", "）"),
        ("-", "－"),
        ("_", "——"),
        ("+", "＋"),
        ("=", "＝"),
    ];
    let alternates: &[(&str, &[&str])] = &[
        ("<", &["《", "〈", "«", "‹"]),
        (">", &["》", "〉", "»", "›"]),
        ("/", &["／", "÷"]),
        ("\\", &["、", "＼"]),
        ("|", &["·", "｜", "§", "¦"]),
        ("@", &["＠", "☯"]),
        ("#", &["＃", "⌘"]),
        ("%", &["％", "°", "℃"]),
        ("$", &["￥", "$", "€", "£", "¥", "¢", "¤"]),
        ("*", &["＊", "·", "・", "×", "※", "❂"]),
        ("[", &["「", "【", "〔", "［"]),
        ("]", &["」", "】", "〕", "］"]),
        ("{", &["『", "〖", "｛"]),
        ("}", &["』", "〗", "｝"]),
    ];

    let mut map: BTreeMap<String, Punctuation> = commits
        .iter()
        .map(|(key, text)| (key.to_string(), Punctuation::Commit(text.to_string())))
        .collect();
    for (key, items) in alternates {
        map.insert(
            key.to_string(),
            Punctuation::Alternate(items.iter().map(|item| item.to_string()).collect()),
        );
    }
    map.insert(
        "'".to_string(),
        Punctuation::Pair("‘".to_string(), "’".to_string()),
    );
    map.insert(
        "\"".to_string(),
        Punctuation::Pair("“".to_string(), "”".to_string()),
    );
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mojia-punct-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builtin_matches_rime_ice() {
        let table = PunctTable::builtin();
        assert_eq!(
            table.half_shape.get(","),
            Some(&Punctuation::Commit("，".to_string()))
        );
        assert_eq!(
            table.half_shape.get("/"),
            Some(&Punctuation::Commit("/".to_string())),
            "rime-ice commits the half-width slash"
        );
        assert_eq!(
            table.half_shape.get("["),
            Some(&Punctuation::Commit("【".to_string()))
        );
        assert_eq!(
            table.full_shape.get("<"),
            Some(&Punctuation::Alternate(vec![
                "《".to_string(),
                "〈".to_string(),
                "«".to_string(),
                "‹".to_string()
            ]))
        );
        assert!(table.symbols.is_empty());
        assert!(!table.has_symbols());
    }

    #[test]
    fn reads_punctuation_and_symbols_files() {
        let dir = temp_dir("files");
        std::fs::write(
            dir.join("punctuation.yaml"),
            r#"half_shape:
  ",": "，"
  "<": [ 《, 〈 ]
  "'": { pair: [ ‘, ’ ] }
full_shape:
  "!": { commit: "！" }
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("symbols_v.yaml"),
            "symbols:\n  'vfh': [ ©, ® ]\n  'vbd': [ 、, 。 ]\n",
        )
        .unwrap();

        let table = PunctTable::load(&dir);
        assert_eq!(
            table.half_shape.get("<"),
            Some(&Punctuation::Alternate(vec![
                "《".to_string(),
                "〈".to_string()
            ]))
        );
        assert_eq!(
            table.half_shape.get("'"),
            Some(&Punctuation::Pair("‘".to_string(), "’".to_string()))
        );
        assert_eq!(
            table.full_shape.get("!"),
            Some(&Punctuation::Commit("！".to_string()))
        );
        assert_eq!(
            table.symbol_candidates("vfh"),
            Some(&["©".to_string(), "®".to_string()][..])
        );
        assert_eq!(table.symbol_candidates("nope"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn definitions_convert_to_config_items() {
        let commit = Punctuation::Commit("，".to_string()).to_config_item();
        assert!(matches!(commit, ConfigItem::Scalar(_)));

        let alternate =
            Punctuation::Alternate(vec!["《".to_string(), "〈".to_string()]).to_config_item();
        match alternate {
            ConfigItem::List(list) => assert_eq!(list.seq.len(), 2),
            other => panic!("expected a list, got {other:?}"),
        }

        let pair = Punctuation::Pair("‘".to_string(), "’".to_string()).to_config_item();
        match pair {
            ConfigItem::Map(map) => assert!(map.has_key("pair")),
            other => panic!("expected a map, got {other:?}"),
        }
    }
}
