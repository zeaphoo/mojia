//! DictCompiler: orchestrate building binary dictionary files from
//! rime-ice .dict.yaml source files.
//!
//! Build pipeline:
//! 1. EntryCollector.Collect(dict_files) → syllabary + RawDictEntry list
//! 2. Prism.Build(syllabary) → double-array trie
//! 3. Resolve RawCode → Code (syllable IDs via Prism)
//! 4. Vocabulary.Build(syllabary, entries) → code→ShortDictEntry
//! 5. Table.Build(vocabulary) → hierarchical index
//! 6. Serialize Prism + Table to binary files

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use crate::dict_entry::ShortDictEntry;
use crate::entry_collector::{CharPinyinTable, EntryCollector};
use crate::prism::{Prism, PrismData, TrieData};
use crate::syllable_id::Code;
use crate::string_table::StringTable;
use crate::table::{Entry, HeadIndexNode, LongEntry, PhraseIndex, Table, TrunkIndexNode};
use crate::vocabulary::Vocabulary;

/// Compiled dictionary output.
#[derive(Debug, Clone)]
pub struct CompiledDict {
    pub prism: Prism,
    pub table: Table,
    pub syllabary: Vec<String>,
    pub num_entries: usize,
    pub skipped: usize,
}

/// Compile dictionary files from rime-ice .dict.yaml sources.
pub fn compile_dict(dict_path: &Path, dict_root: &Path) -> Result<CompiledDict, CompileError> {
    // Phase 1: Collect entries from dict files
    let mut collector = EntryCollector::new();
    collector.collect_file(dict_path, dict_root)?;

    if collector.entries.is_empty() {
        return Err(CompileError::NoEntries);
    }

    // Phase 2: Build syllabary
    let syllabary: Vec<String> = collector.syllabary.iter().cloned().collect();

    // Phase 3: Build Prism from syllabary
    let prism = Prism::build(&collector.syllabary, None);

    // Phase 4: Build Vocabulary by resolving RawCode → Code
    let mut vocabulary = Vocabulary::new();
    let mut unresolved = 0usize;

    for entry in &collector.entries {
        let code = resolve_code(&entry.raw_code, &prism);
        if code.is_empty() {
            unresolved += 1;
            continue;
        }

        let short_entry = Arc::new(ShortDictEntry::new(&entry.text, code.clone(), entry.weight));
        if let Some(entries_vec) = vocabulary.locate_entries(&code) {
            entries_vec.push(short_entry);
        }
    }

    vocabulary.sort_homophones();

    // Phase 5: Build Table from vocabulary
    let index_entries = vocabulary.collect_index_entries();
    let table = Table::build(&syllabary, &index_entries);

    Ok(CompiledDict {
        prism,
        table,
        syllabary,
        num_entries: collector.entries.len() - unresolved,
        skipped: collector.skipped + unresolved,
    })
}

/// Resolve a RawCode (pinyin syllable strings) to Code (syllable IDs).
fn resolve_code(raw: &crate::dict_entry::RawCode, prism: &Prism) -> Code {
    let mut code = Code::new();
    for syl in raw.iter() {
        match prism.get_syllable_id(syl) {
            Some(id) => code.push(id),
            None => return Code::new(),
        }
    }
    code
}

/// Build a char→pinyin lookup table from single-character entries.
pub fn build_char_pinyin_table(collector: &EntryCollector) -> CharPinyinTable {
    let mut table = CharPinyinTable::new();
    table.build_from_entries(&collector.entries);
    table
}

/// Save compiled dictionary to .prism.bin and .table.bin files.
pub fn save_compiled_dict(
    compiled: &CompiledDict,
    prism_path: &Path,
    table_path: &Path,
) -> Result<(), CompileError> {
    save_prism(&compiled.prism, prism_path)?;
    save_table(&compiled.table, table_path)?;
    Ok(())
}

/// Load compiled dictionary from .prism.bin and .table.bin files.
pub fn load_compiled_dict(prism_path: &Path, table_path: &Path) -> Result<CompiledDict, CompileError> {
    let prism = load_prism(prism_path)?;
    let table = load_table(table_path)?;
    let syllabary = table.get_syllabary().to_vec();
    let num_entries = table.num_entries();

    Ok(CompiledDict {
        prism,
        table,
        syllabary,
        num_entries,
        skipped: 0,
    })
}

// ── Binary serialization ────────────────────────────────────────────

const PRISM_MAGIC: &[u8] = b"PRISM\0";
const TABLE_MAGIC: &[u8] = b"TABLE\0";
const CURRENT_VERSION: u32 = 1;

fn write_u32<W: Write>(w: &mut W, v: u32) -> Result<(), CompileError> {
    w.write_all(&v.to_le_bytes())?;
    Ok(())
}

fn write_i32<W: Write>(w: &mut W, v: i32) -> Result<(), CompileError> {
    w.write_all(&v.to_le_bytes())?;
    Ok(())
}

#[allow(dead_code)]
fn write_f32<W: Write>(w: &mut W, v: f32) -> Result<(), CompileError> {
    w.write_all(&v.to_le_bytes())?;
    Ok(())
}

fn write_str<W: Write>(w: &mut W, s: &str) -> Result<(), CompileError> {
    write_u32(w, s.len() as u32)?;
    w.write_all(s.as_bytes())?;
    Ok(())
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, CompileError> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_i32<R: Read>(r: &mut R) -> Result<i32, CompileError> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(i32::from_le_bytes(buf))
}

#[allow(dead_code)]
fn read_f32<R: Read>(r: &mut R) -> Result<f32, CompileError> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    Ok(f32::from_le_bytes(buf))
}

fn read_str<R: Read>(r: &mut R) -> Result<String, CompileError> {
    let len = read_u32(r)? as usize;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8(buf).map_err(|e| CompileError::Format(format!("utf-8: {}", e)))?)
}

// ── Prism binary format ──────────────────────────────────────────────
//
// [magic: b"PRISM\0" (6 bytes)]
// [version: u32]
// [alphabet: str]
// [syllable_count: u32]
// [syllable_table: count × str]
// [syllable_map_count: u32]
// [syllable_map: count × (syllable: str, id: i32)]
// [base_len: u32]
// [base: base_len × i32]
// [check_len: u32]
// [check: check_len × i32]
// [terminals_len: u32]
// [terminals: terminals_len × i32]  (-1 = None, otherwise Some(value))

fn save_prism(prism: &Prism, path: &Path) -> Result<(), CompileError> {
    let data = prism.export_data();

    let mut buf = Vec::new();
    buf.write_all(PRISM_MAGIC)?;
    write_u32(&mut buf, CURRENT_VERSION)?;

    write_str(&mut buf, &data.alphabet)?;

    write_u32(&mut buf, data.syllable_table.len() as u32)?;
    for syl in &data.syllable_table {
        write_str(&mut buf, syl)?;
    }

    write_u32(&mut buf, data.syllable_map.len() as u32)?;
    for (syl, id) in &data.syllable_map {
        write_str(&mut buf, syl)?;
        write_i32(&mut buf, *id)?;
    }

    write_u32(&mut buf, data.trie_data.base.len() as u32)?;
    for &v in &data.trie_data.base {
        write_i32(&mut buf, v)?;
    }

    write_u32(&mut buf, data.trie_data.check.len() as u32)?;
    for &v in &data.trie_data.check {
        write_i32(&mut buf, v)?;
    }

    write_u32(&mut buf, data.trie_data.terminals.len() as u32)?;
    for &v in &data.trie_data.terminals {
        match v {
            Some(val) => write_i32(&mut buf, val)?,
            None => write_i32(&mut buf, -1)?,
        }
    }

    fs::write(path, &buf)?;
    Ok(())
}

fn load_prism(path: &Path) -> Result<Prism, CompileError> {
    let data = fs::read(path)?;
    let mut cursor = &data[..];

    let mut magic = [0u8; 6];
    cursor.read_exact(&mut magic)?;
    if &magic != PRISM_MAGIC {
        return Err(CompileError::Format("bad prism magic".into()));
    }
    let _version = read_u32(&mut cursor)?;

    let alphabet = read_str(&mut cursor)?;

    let syl_count = read_u32(&mut cursor)? as usize;
    let mut syllable_table = Vec::with_capacity(syl_count);
    for _ in 0..syl_count {
        syllable_table.push(read_str(&mut cursor)?);
    }

    let map_count = read_u32(&mut cursor)? as usize;
    let mut syllable_map: Vec<(String, i32)> = Vec::with_capacity(map_count);
    for _ in 0..map_count {
        let syl = read_str(&mut cursor)?;
        let id = read_i32(&mut cursor)?;
        syllable_map.push((syl, id));
    }

    let base_len = read_u32(&mut cursor)? as usize;
    let mut base = Vec::with_capacity(base_len);
    for _ in 0..base_len {
        base.push(read_i32(&mut cursor)?);
    }

    let check_len = read_u32(&mut cursor)? as usize;
    let mut check = Vec::with_capacity(check_len);
    for _ in 0..check_len {
        check.push(read_i32(&mut cursor)?);
    }

    let terminals_len = read_u32(&mut cursor)? as usize;
    let mut terminals = Vec::with_capacity(terminals_len);
    for _ in 0..terminals_len {
        let v = read_i32(&mut cursor)?;
        terminals.push(if v == -1 { None } else { Some(v) });
    }

    let size = base.len();
    let trie = TrieData { base, check, terminals, size };
    let prism_data = PrismData {
        trie_data: trie,
        syllable_table,
        syllable_map,
        alphabet,
        num_syllables: syl_count,
    };

    Ok(Prism::from_data(prism_data))
}

// ── Table binary format ──────────────────────────────────────────────
//
// [magic: b"TABLE\0" (6 bytes)]
// [version: u32]
// [syllabary_count: u32]
// [syllabary: count × str]
// [string_table_count: u32]
// [string_table: count × str]
// [index_size: u32]
// [index: index_size × HeadIndexNode]
//
// HeadIndexNode:
//   [entry_count: u32]
//   [entries: entry_count × Entry(text_id: u32, weight: f32)]
//   [next_level: PhraseIndex | 0xFF if none]
//
// PhraseIndex:
//   [tag: u8 (0=Trunk, 1=Tail)]
//   Trunk: [node_count: u32]
//          [nodes: node_count × TrunkIndexNode]
//   Tail: [entry_count: u32]
//         [entries: entry_count × (extra_code_len: u32, extra_code: i32[], entry: Entry)]

fn save_table(table: &Table, path: &Path) -> Result<(), CompileError> {
    let mut buf = Vec::new();
    buf.write_all(TABLE_MAGIC)?;
    write_u32(&mut buf, CURRENT_VERSION)?;

    // Syllabary
    let syllabary = table.get_syllabary();
    write_u32(&mut buf, syllabary.len() as u32)?;
    for s in syllabary {
        write_str(&mut buf, s)?;
    }

    // String table (IDs are positional)
    let strings = table.string_table().strings();
    write_u32(&mut buf, strings.len() as u32)?;
    for s in strings {
        write_str(&mut buf, s)?;
    }

    // Hierarchical index
    let index = table.index();
    write_u32(&mut buf, index.len() as u32)?;
    for head in index {
        write_entries(&mut buf, &head.entries)?;
        write_phrase_index(&mut buf, head.next_level.as_ref())?;
    }

    write_u32(&mut buf, table.num_entries() as u32)?;

    fs::write(path, &buf)?;
    Ok(())
}

fn load_table(path: &Path) -> Result<Table, CompileError> {
    let data = fs::read(path)?;
    let mut cursor = &data[..];

    let mut magic = [0u8; 6];
    cursor.read_exact(&mut magic)?;
    if &magic != TABLE_MAGIC {
        return Err(CompileError::Format("bad table magic".into()));
    }
    let version = read_u32(&mut cursor)?;
    if version != CURRENT_VERSION {
        return Err(CompileError::Format(format!(
            "unsupported table version {version}"
        )));
    }

    let syllabary_count = read_u32(&mut cursor)? as usize;
    let mut syllabary = Vec::with_capacity(syllabary_count);
    for _ in 0..syllabary_count {
        syllabary.push(read_str(&mut cursor)?);
    }

    let string_count = read_u32(&mut cursor)? as usize;
    let mut strings = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        strings.push(read_str(&mut cursor)?);
    }

    let index_size = read_u32(&mut cursor)? as usize;
    let mut index = Vec::with_capacity(index_size);
    for _ in 0..index_size {
        let entries = read_entries(&mut cursor)?;
        let next_level = read_phrase_index(&mut cursor)?;
        index.push(HeadIndexNode { entries, next_level });
    }

    let num_entries = read_u32(&mut cursor)? as usize;
    let num_syllables = syllabary.len();

    Ok(Table::from_parts(
        syllabary,
        StringTable::from_strings(strings),
        index,
        num_entries,
        num_syllables,
    ))
}

// ── Table binary helpers ─────────────────────────────────────────────

fn write_entries<W: Write>(w: &mut W, entries: &[Entry]) -> Result<(), CompileError> {
    write_u32(w, entries.len() as u32)?;
    for entry in entries {
        write_u32(w, entry.text_id)?;
        write_f32(w, entry.weight)?;
    }
    Ok(())
}

fn read_entries<R: Read>(r: &mut R) -> Result<Vec<Entry>, CompileError> {
    let count = read_u32(r)? as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let text_id = read_u32(r)?;
        let weight = read_f32(r)?;
        entries.push(Entry::new(text_id, weight));
    }
    Ok(entries)
}

const TAG_NONE: u8 = 0;
const TAG_TRUNK: u8 = 1;
const TAG_TAIL: u8 = 2;

fn write_phrase_index<W: Write>(
    w: &mut W,
    index: Option<&PhraseIndex>,
) -> Result<(), CompileError> {
    match index {
        None => {
            w.write_all(&[TAG_NONE])?;
        }
        Some(PhraseIndex::Trunk(nodes)) => {
            w.write_all(&[TAG_TRUNK])?;
            write_u32(w, nodes.len() as u32)?;
            for node in nodes {
                write_i32(w, node.key)?;
                write_entries(w, &node.entries)?;
                write_phrase_index(w, node.next_level.as_ref())?;
            }
        }
        Some(PhraseIndex::Tail(entries)) => {
            w.write_all(&[TAG_TAIL])?;
            write_u32(w, entries.len() as u32)?;
            for long in entries {
                write_u32(w, long.extra_code.len() as u32)?;
                for code in &long.extra_code {
                    write_i32(w, *code)?;
                }
                write_u32(w, long.entry.text_id)?;
                write_f32(w, long.entry.weight)?;
            }
        }
    }
    Ok(())
}

fn read_phrase_index<R: Read>(r: &mut R) -> Result<Option<PhraseIndex>, CompileError> {
    let mut tag = [0u8; 1];
    r.read_exact(&mut tag)?;
    match tag[0] {
        TAG_NONE => Ok(None),
        TAG_TRUNK => {
            let count = read_u32(r)? as usize;
            let mut nodes = Vec::with_capacity(count);
            for _ in 0..count {
                let key = read_i32(r)?;
                let entries = read_entries(r)?;
                let next_level = read_phrase_index(r)?;
                nodes.push(TrunkIndexNode { key, entries, next_level });
            }
            Ok(Some(PhraseIndex::Trunk(nodes)))
        }
        TAG_TAIL => {
            let count = read_u32(r)? as usize;
            let mut entries = Vec::with_capacity(count);
            for _ in 0..count {
                let extra_len = read_u32(r)? as usize;
                let mut extra_code = Vec::with_capacity(extra_len);
                for _ in 0..extra_len {
                    extra_code.push(read_i32(r)?);
                }
                let text_id = read_u32(r)?;
                let weight = read_f32(r)?;
                entries.push(LongEntry::new(extra_code, text_id, weight));
            }
            Ok(Some(PhraseIndex::Tail(entries)))
        }
        other => Err(CompileError::Format(format!(
            "bad phrase index tag {other}"
        ))),
    }
}

// ── Error type ──────────────────────────────────────────────────────

#[derive(Debug)]
pub enum CompileError {
    Io(String),
    Format(String),
    Collection(String),
    NoEntries,
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::Io(msg) => write!(f, "IO: {}", msg),
            CompileError::Format(msg) => write!(f, "format: {}", msg),
            CompileError::Collection(msg) => write!(f, "collection: {}", msg),
            CompileError::NoEntries => write!(f, "no entries collected"),
        }
    }
}

impl std::error::Error for CompileError {}

impl From<std::io::Error> for CompileError {
    fn from(e: std::io::Error) -> Self {
        CompileError::Io(e.to_string())
    }
}

impl From<super::entry_collector::CollectionError> for CompileError {
    fn from(e: super::entry_collector::CollectionError) -> Self {
        CompileError::Collection(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_compile_base_dict() {
        let dict_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".links/rime-ice/cn_dicts");

        if !dict_root.exists() {
            eprintln!("Skipping test — rime-ice dicts not found");
            return;
        }

        let base_path = dict_root.join("base.dict.yaml");
        if !base_path.exists() {
            eprintln!("Skipping test — base.dict.yaml not found");
            return;
        }

        let compiled = compile_dict(&base_path, &dict_root).unwrap();
        assert!(compiled.num_entries > 0, "should have entries");
        assert!(!compiled.syllabary.is_empty(), "should have syllables");
        assert!(compiled.prism.num_syllables() > 0, "prism should have syllables");

        assert!(compiled.prism.has_key("ni"), "ni should be in prism");
        assert!(compiled.prism.has_key("hao"), "hao should be in prism");

        eprintln!("Compiled {} entries, {} syllables (skipped: {})",
                  compiled.num_entries, compiled.syllabary.len(), compiled.skipped);
    }

    #[test]
    fn test_table_binary_roundtrip() {
        use crate::dict_entry::ShortDictEntry;
        use crate::syllable_id::Code;
        use crate::vocabulary::Vocabulary;
        use std::sync::Arc;

        let syllabary: Vec<String> =
            vec!["ni".into(), "hao".into(), "shi".into(), "jie".into()];
        let prism = Prism::build(&syllabary.iter().cloned().collect(), None);
        let ni = prism.get_syllable_id("ni").unwrap();
        let hao = prism.get_syllable_id("hao").unwrap();
        let shi = prism.get_syllable_id("shi").unwrap();
        let jie = prism.get_syllable_id("jie").unwrap();

        let mut vocab = Vocabulary::new();
        vocab
            .locate_entries(&Code::from_slice(&[ni]))
            .unwrap()
            .push(Arc::new(ShortDictEntry::new("你", Code::from_slice(&[ni]), 900.0)));
        vocab
            .locate_entries(&Code::from_slice(&[ni, hao]))
            .unwrap()
            .push(Arc::new(ShortDictEntry::new(
                "你好",
                Code::from_slice(&[ni, hao]),
                1000.0,
            )));
        vocab
            .locate_entries(&Code::from_slice(&[shi, jie]))
            .unwrap()
            .push(Arc::new(ShortDictEntry::new(
                "世界",
                Code::from_slice(&[shi, jie]),
                800.0,
            )));
        vocab.sort_homophones();

        let table = Table::build(&syllabary, &vocab.collect_index_entries());
        assert_eq!(table.num_entries(), 3);

        let dir = std::env::temp_dir().join(format!("yunshu-table-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("table.bin");
        save_table(&table, &path).unwrap();
        let restored = load_table(&path).unwrap();

        assert_eq!(restored.num_entries(), 3);
        assert_eq!(restored.num_syllables(), syllabary.len());
        assert_eq!(restored.get_syllabary(), &syllabary[..]);

        let mut acc = restored.query_words(ni);
        let mut words = Vec::new();
        loop {
            match acc.entry() {
                Some(e) => words.push(restored.get_entry_text(e.text_id).unwrap().to_string()),
                None => break,
            }
            if !acc.next() {
                break;
            }
        }
        assert_eq!(words, vec!["你".to_string()]);

        let phrase = restored.query_phrases(&Code::from_slice(&[ni, hao]));
        assert!(!phrase.is_exhausted(), "ni hao phrase should survive roundtrip");
    }

    #[test]
    fn test_prism_roundtrip() {
        use std::collections::BTreeSet;
        let mut syllabary = BTreeSet::new();
        syllabary.insert("ni".to_string());
        syllabary.insert("hao".to_string());
        syllabary.insert("shi".to_string());

        let prism = Prism::build(&syllabary, None);
        let data = prism.export_data();
        let restored = Prism::from_data(data);

        assert_eq!(prism.num_syllables(), restored.num_syllables());
        assert!(restored.has_key("ni"));
        assert!(restored.has_key("hao"));
        assert_eq!(prism.get_syllable_id("ni"), restored.get_syllable_id("ni"));
    }
}
