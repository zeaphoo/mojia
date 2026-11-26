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
