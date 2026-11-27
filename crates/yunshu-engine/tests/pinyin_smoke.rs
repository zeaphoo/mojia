//! End-to-end core smoke test: compile the bundled dictionary, load it, and
//! make sure typing "nihao" produces 你好.

use std::path::PathBuf;

use yunshu_core::{compile_dict, save_compiled_dict};
use yunshu_core::{Dictionary, Engine as _, KeyAction, PinyinEngine, Schema};

const MINI_DICT: &str = include_str!("../../../data/mini.dict.yaml");

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yunshu-test-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn typing_nihao_yields_candidates() {
    let dir = temp_dir("pinyin");
    let dict_path = dir.join("mini.dict.yaml");
    std::fs::write(&dict_path, MINI_DICT).unwrap();

    let compiled = compile_dict(&dict_path, &dir).unwrap();
    let prism = dir.join("pinyin.prism.bin");
    let table = dir.join("pinyin.table.bin");
    save_compiled_dict(&compiled, &prism, &table).unwrap();

    let dict = Dictionary::load(&prism, &table).unwrap();
    let mut engine = PinyinEngine::with_schema_shared(
        Some(std::sync::Arc::new(dict)),
        Schema::default_pinyin(),
    );

    let mut last = KeyAction::Forward;
    for ch in "nihao".chars() {
        last = engine.process_key(ch as u32, 0, true);
    }

    match last {
        KeyAction::Update { candidates, .. } => {
            assert!(
                candidates.iter().any(|c| c == "你好"),
                "expected 你好 in candidates, got {candidates:?}"
            );
        }
        other => panic!("expected Update after typing nihao, got {other:?}"),
    }
}

/// Phrases longer than the table's three-syllable index must only be offered
/// for input that actually spells them.
///
/// The dictionary compiler used to truncate every code to three syllables, so
/// 输入法匠 (shu ru fa jiang) was filed under "shu ru fa" and offered as a
/// candidate for 输入法 — and the sentence composer happily built sentences out
/// of those phantom spans.
#[test]
fn long_phrase_only_matches_its_own_input() {
    use yunshu_core::Engine as _;

    let dir = temp_dir("longphrase");
    let dict_path = dir.join("long.dict.yaml");
    std::fs::write(
        &dict_path,
        "---\nname: long\nversion: \"0.1\"\n...\n\
         输入法\tshu ru fa\t1000\n\
         输入法匠\tshu ru fa jiang\t100\n\
         输入\tshu ru\t900\n\
         书\tshu\t800\n",
    )
    .unwrap();
    let compiled = compile_dict(&dict_path, &dir).unwrap();
    let prism = dir.join("pinyin.prism.bin");
    let table = dir.join("pinyin.table.bin");
    save_compiled_dict(&compiled, &prism, &table).unwrap();
    let dict = Dictionary::load(&prism, &table).unwrap();

    let mut engine = PinyinEngine::with_schema_shared(
        Some(std::sync::Arc::new(dict)),
        Schema::default_pinyin(),
    );
    let candidates = |engine: &mut PinyinEngine, input: &str| -> Vec<String> {
        for ch in input.chars() {
            engine.process_key(ch as u32, 0, true);
        }
        match engine.compose_now() {
            KeyAction::Update { candidates, .. } => candidates,
            other => panic!("expected Update for {input}, got {other:?}"),
        }
    };

    let short = candidates(&mut engine, "shurufa");
    assert!(short.contains(&"输入法".to_string()), "got {short:?}");
    assert!(
        !short.contains(&"输入法匠".to_string()),
        "a longer phrase must not be a candidate for its prefix: {short:?}"
    );

    let full = candidates(&mut engine, "shurufajiang");
    assert!(
        full.contains(&"输入法匠".to_string()),
        "the phrase must still be found for its own input: {full:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
