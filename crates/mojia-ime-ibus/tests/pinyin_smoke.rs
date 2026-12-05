//! End-to-end core smoke test: compile the bundled dictionary, load it, and
//! make sure typing "nihao" produces 你好.

use std::path::PathBuf;

use mojia_ime_core::{compile_dict, save_compiled_dict};
use mojia_ime_core::{Dictionary, Engine as _, KeyAction, PinyinEngine, Schema};

const MINI_DICT: &str = include_str!("../../../data/ime/mini.dict.yaml");

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mojia-test-{tag}-{}", std::process::id()));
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
    let mut engine =
        PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), Schema::default_pinyin());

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
    use mojia_ime_core::Engine as _;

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

    let mut engine =
        PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), Schema::default_pinyin());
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
    use mojia_ime_core::Engine as _;
    use std::panic::catch_unwind;

    let dir = temp_dir("bs-empty");
    let dict_path = dir.join("mini.dict.yaml");
    std::fs::write(&dict_path, MINI_DICT).unwrap();
    let compiled = compile_dict(&dict_path, &dir).unwrap();
    let prism = dir.join("pinyin.prism.bin");
    let table = dir.join("pinyin.table.bin");
    save_compiled_dict(&compiled, &prism, &table).unwrap();
    let dict = Dictionary::load(&prism, &table).unwrap();
    let mut engine =
        PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), Schema::default_pinyin());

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
    assert!(
        preedit.text.is_empty(),
        "preedit should be empty: {preedit:?}"
    );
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
    use mojia_ime_core::Engine as _;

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
        0x20,   // space
        0xFF0D, // Return
        0xFF08, // Backspace
        0xff1b, // Escape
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
            assert!(ok.is_ok(), "panicked on key sequence {:x?}", seq);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Selecting a candidate that covers only part of the input must keep the
/// composition alive: `woshige` → select `我是` (woshi) → the panel still shows
/// candidates for the remaining `ge`.
#[test]
fn partial_selection_keeps_remaining_input_composing() {
    use mojia_ime_core::Engine as _;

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
    let mut engine =
        PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), Schema::default_pinyin());

    for ch in "woshige".chars() {
        engine.process_key(ch as u32, 0, true);
    }

    let candidates = engine.candidate_strings();
    let index = candidates
        .iter()
        .position(|text| text == "我是")
        .unwrap_or_else(|| panic!("我是 missing from {candidates:?}"));

    assert!(
        index < 9,
        "the test selects with a number key: {candidates:?}"
    );
    let key = b'1' as u32 + index as u32;
    match engine.process_key(key, 0, true) {
        KeyAction::Update {
            preedit,
            candidates,
            ..
        } => {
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

/// Return after a partial selection must commit the confirmed prefix followed
/// by the raw input that is still being composed (`ceshipush` → select `测试`
/// → Enter → `测试push`), like librime's `commit_composition`.
///
/// Both paths are covered: the default schema without an editor processor
/// (the engine's basic Return handling) and a schema with `express_editor`,
/// whose Return is bound to `commit_raw_input` and truncates the last segment
/// before committing.
#[test]
fn enter_after_partial_selection_commits_unselected_remainder() {
    use mojia_ime_core::Engine as _;

    for (tag, with_editor) in [("partial-enter", false), ("partial-enter-editor", true)] {
        let dir = temp_dir(tag);
        let dict_path = dir.join(format!("{tag}.dict.yaml"));
        std::fs::write(
            &dict_path,
            "---\nname: partial-enter\nversion: \"0.1\"\n...\n\
             测试\tce shi\t1000\n\
             测\tce\t900\n\
             试\tshi\t800\n\
             普\tpu\t700\n",
        )
        .unwrap();
        let compiled = compile_dict(&dict_path, &dir).unwrap();
        let prism = dir.join("pinyin.prism.bin");
        let table = dir.join("pinyin.table.bin");
        save_compiled_dict(&compiled, &prism, &table).unwrap();
        let dict = Dictionary::load(&prism, &table).unwrap();
        let mut schema = Schema::default_pinyin();
        if with_editor {
            schema.engine_processors.push("express_editor".to_string());
        }
        let mut engine = PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), schema);

        for ch in "ceshipush".chars() {
            engine.process_key(ch as u32, 0, true);
        }

        let candidates = engine.candidate_strings();
        let index = candidates
            .iter()
            .position(|text| text == "测试")
            .unwrap_or_else(|| panic!("测试 missing from {candidates:?}"));
        assert!(
            index < 9,
            "the test selects with a number key: {candidates:?}"
        );
        let key = b'1' as u32 + index as u32;
        match engine.process_key(key, 0, true) {
            KeyAction::Update { preedit, .. } => {
                assert!(
                    preedit.starts_with("测试"),
                    "partial selection should keep composing: {preedit:?}"
                );
            }
            other => panic!("partial selection should keep composing, got {other:?}"),
        }

        match engine.process_key(0xFF0D, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "测试push", "schema: {tag}"),
            other => panic!("Enter should commit prefix + raw remainder, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Build an engine for the literal-segment tests. The dictionary has enough
/// `you` candidates to exercise digit selection, plus `ge` for the remainder
/// of `40ge`.
fn literal_test_engine(tag: &str, with_editor: bool) -> (PinyinEngine, PathBuf) {
    let dir = temp_dir(tag);
    let dict_path = dir.join(format!("{tag}.dict.yaml"));
    std::fs::write(
        &dict_path,
        "---\nname: literal\nversion: \"0.1\"\n...\n\
         个\tge\t900\n\
         有\tyou\t1000\n\
         又\tyou\t900\n\
         右\tyou\t800\n\
         优\tyou\t700\n\
         由\tyou\t600\n",
    )
    .unwrap();
    let compiled = compile_dict(&dict_path, &dir).unwrap();
    let prism = dir.join("pinyin.prism.bin");
    let table = dir.join("pinyin.table.bin");
    save_compiled_dict(&compiled, &prism, &table).unwrap();
    let dict = Dictionary::load(&prism, &table).unwrap();
    let mut schema = Schema::default_pinyin();
    if with_editor {
        schema.engine_processors.push("express_editor".to_string());
    }
    let engine = PinyinEngine::with_schema_shared(Some(std::sync::Arc::new(dict)), schema);
    (engine, dir)
}

fn type_str(engine: &mut PinyinEngine, input: &str) -> KeyAction {
    use mojia_ime_core::Engine as _;
    let mut last = KeyAction::Forward;
    for ch in input.chars() {
        last = engine.process_key(ch as u32, 0, true);
    }
    last
}

/// Digits only join a composition that is already there. With nothing
/// composing they are the application's, so no panel opens: `1password` is
/// typed straight into the application.
#[test]
fn digits_alone_go_to_the_application() {
    use mojia_ime_core::Engine as _;

    for (tag, with_editor) in [("literal-digits", false), ("literal-digits-editor", true)] {
        let (mut engine, dir) = literal_test_engine(tag, with_editor);
        for ch in "400".chars() {
            assert!(
                matches!(engine.process_key(ch as u32, 0, true), KeyAction::Forward),
                "a leading digit must not open a panel: {tag}"
            );
        }
        assert!(engine.candidate_strings().is_empty(), "schema: {tag}");
        assert!(engine.context().input.is_empty(), "schema: {tag}");

        // Inside a composition the digits are text again, and the run is
        // offered as a whole (`400`), selectable with Space.
        engine.append_text("400");
        assert_eq!(
            engine.candidate_strings(),
            vec!["400".to_string()],
            "digits join a composition that exists: {tag}"
        );
        match engine.process_key(0x0020, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "400", "schema: {tag}"),
            other => panic!("Space should commit the literal candidate, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `40ge` starts with a literal `40` segment followed by a pinyin `ge`
/// segment. Space confirms `40` and keeps composing `ge`.
#[test]
fn literal_prefix_selection_keeps_remaining_pinyin() {
    for (tag, with_editor) in [("literal-prefix", false), ("literal-prefix-editor", true)] {
        let (mut engine, dir) = literal_test_engine(tag, with_editor);
        match engine.append_text("40ge") {
            KeyAction::Update { preedit, .. } => assert_eq!(
                preedit, "40ge",
                "the literal segment must show everything the user typed: {tag}"
            ),
            other => panic!("typing 40ge should update the panel, got {other:?}"),
        }
        assert_eq!(
            engine.candidate_strings(),
            vec!["40".to_string(), "40ge".to_string()],
            "the 40 prefix must come first: {tag}"
        );

        match engine.process_key(0x0020, 0, true) {
            KeyAction::Update { candidates, .. } => assert!(
                candidates.iter().any(|candidate| candidate == "个"),
                "confirming 40 should offer ge candidates: {candidates:?}"
            ),
            other => panic!("Space should confirm the 40 prefix, got {other:?}"),
        }

        let index = engine
            .candidate_strings()
            .iter()
            .position(|candidate| candidate == "个")
            .unwrap();
        match engine.choose_candidate(index) {
            KeyAction::Commit(text) => assert_eq!(text, "40个", "schema: {tag}"),
            other => panic!("selecting the remainder should commit, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// In a literal segment Return chooses the highlighted candidate instead of
/// committing the whole raw string.
/// Return is not a candidate-selection key: it commits what the user already
/// chose plus the raw code, even when a literal segment offers candidates.
#[test]
fn literal_segment_return_commits_raw_input() {
    for (tag, with_editor) in [("literal-return", false), ("literal-return-editor", true)] {
        let (mut engine, dir) = literal_test_engine(tag, with_editor);
        engine.append_text("40ge");

        match engine.process_key(0xFF0D, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "40ge", "schema: {tag}"),
            other => panic!("Return should commit the raw input, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Arrows still navigate a literal segment; Space then picks the highlighted
/// candidate (the whole `40ge` here).
#[test]
fn literal_segment_candidates_are_navigable() {
    for (tag, with_editor) in [("literal-nav", false), ("literal-nav-editor", true)] {
        let (mut engine, dir) = literal_test_engine(tag, with_editor);
        engine.append_text("40ge");
        assert_eq!(
            engine.candidate_strings(),
            vec!["40".to_string(), "40ge".to_string()]
        );

        engine.process_key(0xFF54, 0, true); // Down
        match engine.process_key(0x0020, 0, true) {
            KeyAction::Commit(text) => assert_eq!(text, "40ge", "schema: {tag}"),
            other => panic!("Space should pick the highlighted literal candidate, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Digits after a pinyin segment still select candidates. Once that selection
/// commits, a following digit starts a new literal segment.
#[test]
fn pinyin_digits_still_select_candidates() {
    use mojia_ime_core::Engine as _;

    let (mut engine, dir) = literal_test_engine("pinyin-digits", false);
    type_str(&mut engine, "you");
    let candidates = engine.candidate_strings();
    assert!(
        candidates.len() >= 4,
        "need four candidates: {candidates:?}"
    );
    let expected = candidates[3].clone();

    match engine.process_key(b'4' as u32, 0, true) {
        KeyAction::Commit(text) => assert_eq!(text, expected),
        other => panic!("4 should select the fourth candidate, got {other:?}"),
    }

    assert!(
        matches!(engine.process_key(b'0' as u32, 0, true), KeyAction::Forward),
        "after the commit nothing is composing, so 0 is the application's"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// In a mixed literal segment (`40ge`) the digit keys select candidates just
/// like Space: `1` chooses the first candidate (`40`) and keeps `ge`
/// composing. Pure-number literal segments still keep digits as text (see
/// `digit_start_input_stays_literal`).
#[test]
fn digit_selection_matches_space_in_literal_segment() {
    for (tag, with_editor) in [
        ("literal-digit-select", false),
        ("literal-digit-select-editor", true),
    ] {
        let (mut engine, dir) = literal_test_engine(tag, with_editor);
        engine.append_text("40ge");

        match engine.process_key(b'1' as u32, 0, true) {
            KeyAction::Update {
                preedit,
                candidates,
                ..
            } => {
                assert_eq!(preedit, "40 ge", "schema: {tag}");
                assert!(
                    candidates.iter().any(|candidate| candidate == "个"),
                    "1 should choose 40 and offer ge candidates: {candidates:?}"
                );
            }
            other => panic!("1 should choose the first literal candidate, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
