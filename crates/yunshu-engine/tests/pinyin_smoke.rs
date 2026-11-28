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
    engine.process_key(0xFF1B, 0, true); // Escape clears the composition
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

/// Backspacing the composition down to nothing must leave the engine in a
/// usable state.
///
/// `compose()` used to return early for empty input without clearing the
/// composition, so the stale segments were then sliced against an empty input
/// by `get_preedit()`: that panicked inside `ProcessKeyEvent`, the panel never
/// received the update, and the last character appeared to have been deleted.
#[test]
fn backspace_to_empty_clears_composition() {
    use std::panic::catch_unwind;
    use yunshu_core::Engine as _;

    let dir = temp_dir("bs-empty");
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

    for ch in "nihao".chars() {
        engine.process_key(ch as u32, 0, true);
    }
    // The preedit separates recognised syllables (`ni hao`) and keeps an
    // unfinished one as typed (`ni h`).
    assert_eq!(engine.context().get_preedit().text, "ni hao");
    for expected in ["ni ha", "ni h", "ni", "n", ""] {
        let ok = catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.process_key(0xFF08, 0, true);
            engine.context().get_preedit()
        }));
        let preedit = ok.expect("Backspace must not panic");
        assert_eq!(preedit.text, expected, "preedit after Backspace");
    }
    let preedit = engine.context().get_preedit();
    assert!(preedit.text.is_empty(), "preedit should be empty: {preedit:?}");
    assert!(engine.candidates().is_empty());

    // The engine keeps working afterwards.
    for ch in "shi".chars() {
        engine.process_key(ch as u32, 0, true);
    }
    assert_eq!(engine.context().get_preedit().text, "shi");
    let _ = std::fs::remove_dir_all(&dir);
}

/// No key sequence may panic, whatever order the processors leave the context
/// in. This is the cheap net that catches `get_preedit()`-style slicing bugs.
#[test]
fn key_sequences_never_panic() {
    use yunshu_core::Engine as _;

    let dir = temp_dir("keys-fuzz");
    let dict_path = dir.join("mini.dict.yaml");
    std::fs::write(&dict_path, MINI_DICT).unwrap();
    let compiled = compile_dict(&dict_path, &dir).unwrap();
    let prism = dir.join("pinyin.prism.bin");
    let table = dir.join("pinyin.table.bin");
    save_compiled_dict(&compiled, &prism, &table).unwrap();
    let dict = std::sync::Arc::new(Dictionary::load(&prism, &table).unwrap());

    let alphabet: [u32; 8] = [
        b'n' as u32,
        b'i' as u32,
        b',' as u32,
        b'1' as u32,
        0x20,     // space
        0xFF0D,   // Return
        0xFF08,   // Backspace
        0xff1b,   // Escape
    ];
    for len in 1..=3usize {
        for code in 0..alphabet.len().pow(len as u32) {
            let mut n = code;
            let mut seq = Vec::with_capacity(len);
            for _ in 0..len {
                seq.push(alphabet[n % alphabet.len()]);
                n /= alphabet.len();
            }
            let mut engine = PinyinEngine::with_schema_shared(
                Some(std::sync::Arc::clone(&dict)),
                Schema::default_pinyin(),
            );
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for kv in &seq {
                    engine.process_key(*kv, 0, true);
                    engine.context().get_preedit();
                    engine.candidates();
                }
            }));
            assert!(
                ok.is_ok(),
                "panicked on key sequence {:x?}",
                seq
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Selecting a candidate that covers only part of the input must keep the
/// composition alive: `woshige` → select `我是` (woshi) → the panel still shows
/// candidates for the remaining `ge`.
#[test]
fn partial_selection_keeps_remaining_input_composing() {
    use yunshu_core::Engine as _;

    let dir = temp_dir("partial-selection");
    let dict_path = dir.join("partial.dict.yaml");
    std::fs::write(
        &dict_path,
        "---\nname: partial\nversion: \"0.1\"\n...\n\
         我是\two shi\t1000\n\
         个\tge\t900\n\
         是\tshi\t800\n\
         我\two\t700\n",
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

    for ch in "woshige".chars() {
        engine.process_key(ch as u32, 0, true);
    }

    let candidates = engine.candidate_strings();
    let index = candidates
        .iter()
        .position(|text| text == "我是")
        .unwrap_or_else(|| panic!("我是 missing from {candidates:?}"));

    assert!(index < 9, "the test selects with a number key: {candidates:?}");
    let key = b'1' as u32 + index as u32;
    match engine.process_key(key, 0, true) {
        KeyAction::Update { preedit, candidates, .. } => {
            assert_eq!(
                preedit, "我是 ge",
                "preedit should keep the confirmed prefix and the remainder"
            );
            assert_eq!(
                candidates,
                vec!["个".to_string()],
                "the panel should offer candidates for the remaining `ge`"
            );
        }
        other => panic!("partial selection should keep composing, got {other:?}"),
    }

    let index = engine
        .candidate_strings()
        .iter()
        .position(|text| text == "个")
        .unwrap();
    match engine.choose_candidate(index) {
        KeyAction::Commit(text) => assert_eq!(text, "我是个"),
        other => panic!("selecting the last segment should commit, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}
