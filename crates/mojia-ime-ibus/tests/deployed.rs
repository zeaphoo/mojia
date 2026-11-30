//! End-to-end checks against a deployed dictionary (not a unit test fixture).
//!
//! Needs a real dictionary, so it is ignored by default:
//!
//! ```bash
//! mojia-ime-cli data import --from ~/.config/ibus/rime   # once, for opencc/emoji
//! mojia-ime-cli deploy --dict ~/rime-ice/rime_ice.dict.yaml
//! cargo test -p mojia-ime-ibus --test deployed -- --ignored --nocapture
//! ```
//!
//! The schema is built by the same `schema_from_config` the engine uses, so
//! these tests see exactly what a user sees.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mojia_ime_config::Config;
use mojia_ime_core::{Engine, KeyAction, PinyinEngine};
use mojia_ime_ibus::dict;
use mojia_ime_ibus::ibus::engine::schema_from_config;

const INPUTS: &[&str] = &[
    "ni",
    "nihao",
    "zhongguo",
    "shurufa",
    "ceshiyixia",
    "womenyiqiqukankexue",
    // Stress cases: many syllables, many homophones per position.
    "zhonghuarenmingongheguo",
    "shishishishishishishi",
    "nihaoshijie",
];

fn deployed_engine(config: &Config) -> Option<PinyinEngine> {
    let dir = data_dir()?;
    let dictionaries = dict::load_set(&dir, config)?;
    Some(PinyinEngine::with_dictionaries_shared(
        dictionaries,
        schema_from_config(config),
    ))
}

fn data_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("MOJIA_DATA_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok()?;
    Some(base.join("mojia"))
}

fn candidates(engine: &mut PinyinEngine, input: &str) -> Vec<String> {
    engine
        .compose_input(input)
        .candidates
        .into_iter()
        .map(|(text, _comment)| text)
        .collect()
}

#[test]
#[ignore = "needs a deployed dictionary; run with --ignored --nocapture"]
fn emoji_candidates_match_rime_ice() {
    let Some(mut engine) = deployed_engine(&Config::default()) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };
    engine.context_mut().set_option("emoji", true);

    // Reference output from librime 1.10 + rime-ice (`emoji` switch on):
    //   nihao    -> 你好 👋 拟好 ...
    //   zhongguo -> 中国 🇨🇳 种过 ...
    //   shurufa  -> 输入法 输入 书 📖 📚 数 术
    for (input, expected) in [
        ("nihao", vec!["你好", "👋", "拟好"]),
        ("zhongguo", vec!["中国", "🇨🇳", "种过"]),
        ("shurufa", vec!["输入法", "输入", "书", "📖", "📚"]),
    ] {
        let got = candidates(&mut engine, input);
        let head: Vec<&str> = got
            .iter()
            .take(expected.len())
            .map(String::as_str)
            .collect();
        assert_eq!(head, expected, "candidates for {input}: {got:?}");
    }

    // With the switch off the conversion must not leak into the list.
    engine.context_mut().set_option("emoji", false);
    let got = candidates(&mut engine, "nihao");
    assert!(
        got.iter().all(|text| !text.contains('👋')),
        "emoji leaked with the switch off: {got:?}"
    );
}

#[test]
#[ignore = "needs a deployed dictionary; run with --ignored --nocapture"]
fn english_and_phrase_dictionaries_match_rime_ice() {
    let config = Config::default();
    let Some(mut engine) = deployed_engine(&config) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };
    engine.context_mut().set_option("emoji", true);

    // Reference output from librime 1.10 + rime-ice:
    //   hello -> hello 合理了哦 合理了 …
    //   melt  -> 木耳领 mel melt melee melon melts …
    //   m     -> 吗 嘛 呒 呣 没 面 明
    //   u     -> 有 🈶 又 由 up 🆙 us
    for (input, expected_first) in [("hello", "hello"), ("m", "吗"), ("u", "有")] {
        let got = candidates(&mut engine, input);
        assert_eq!(
            got.first().map(String::as_str),
            Some(expected_first),
            "candidates for {input}: {got:?}"
        );
    }

    // Completions come from the English dictionary: `melt` keeps exact first
    // and offers the words that extend it.
    let got = candidates(&mut engine, "melt");
    assert_eq!(got.first().map(String::as_str), Some("melt"), "{got:?}");
    for word in ["melts", "melted", "melting"] {
        assert!(
            got.iter().any(|text| text == word),
            "{word} missing: {got:?}"
        );
    }

    // Pinyin pages are not invaded by English completions.
    let got = candidates(&mut engine, "ni");
    assert_eq!(got.first().map(String::as_str), Some("你"), "{got:?}");
}

#[test]
#[ignore = "needs a deployed dictionary and symbols_v.yaml; run with --ignored --nocapture"]
fn symbol_triggers_offer_rime_ice_symbols() {
    let config = Config::default();
    let Some(mut engine) = deployed_engine(&config) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };
    if !data_dir()
        .map(|dir| dir.join("symbols_v.yaml").exists())
        .unwrap_or(false)
    {
        eprintln!("no symbols_v.yaml in the data directory; skipping");
        return;
    }

    // Reference output from librime 1.10 + rime-ice:
    //   vfh -> © ® ℗ ℠ ™ ℡ ℻ ☇
    //   vbd -> 、。 「」『』【】
    //   v1  -> 一 1️⃣ 壹 ¹ ₁ Ⅰ ⅰ
    for (input, expected) in [
        ("vfh", vec!["©", "®", "℗", "℠", "™"]),
        ("vbd", vec!["、", "。", "「", "」", "『"]),
        ("v1", vec!["一", "壹", "¹", "₁", "Ⅰ"]),
    ] {
        let got = candidates(&mut engine, input);
        let head: Vec<&str> = got
            .iter()
            .take(expected.len())
            .map(String::as_str)
            .collect();
        assert_eq!(head, expected, "symbols for {input}: {got:?}");
    }

    // The real key path has to accept the digits and letters: the speller's
    // alphabet has no digits, so the recognizer accepts them itself.
    engine.reset();
    for ch in "vfh".chars() {
        let action = engine.process_key(ch as u32, 0, true);
        assert!(
            matches!(action, KeyAction::Update { .. } | KeyAction::Consumed),
            "key {ch} was not consumed: {action:?}"
        );
    }
    let texts = engine.candidate_strings();
    assert_eq!(
        texts.first().map(String::as_str),
        Some("©"),
        "typed path: {texts:?}"
    );

    // `v` alone is not a trigger: it stays ordinary input.
    engine.reset();
    for ch in "v".chars() {
        engine.process_key(ch as u32, 0, true);
    }
    let texts = engine.candidate_strings();
    assert!(
        !texts.iter().any(|text| text == "©"),
        "`v` must not open the symbol table: {texts:?}"
    );
}

#[test]
#[ignore = "needs a deployed dictionary; run with --ignored --nocapture"]
fn traditionalization_converts_candidates() {
    if mojia_ime_core::resource::shared_opencc_preset("s2t").is_none() {
        eprintln!("no OpenCC s2t conversion available; skipping");
        return;
    }
    let Some(mut engine) = deployed_engine(&Config::default()) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };
    engine.context_mut().set_option("traditionalization", true);

    let got = candidates(&mut engine, "hanyu");
    assert!(got.iter().any(|text| text == "漢語"), "candidates: {got:?}");

    engine.context_mut().set_option("traditionalization", false);
    let got = candidates(&mut engine, "hanyu");
    assert!(got.iter().all(|text| text != "漢語"), "candidates: {got:?}");
}

#[test]
#[ignore = "needs a deployed dictionary; run with --ignored --nocapture"]
fn paging_reaches_the_whole_candidate_list() {
    let config = Config::default();
    let Some(mut engine) = deployed_engine(&config) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };
    let window = config.menu.page_size * 4;

    engine.context_mut().set_option("emoji", true);
    let snapshot = engine.compose_input("shurufa");
    assert_eq!(
        snapshot.candidates.len(),
        window,
        "one keystroke prepares four pages"
    );

    // Page to the end: the menu keeps producing candidates past the window the
    // last keystroke materialised, and the panel must see them.
    let mut seen = snapshot.candidates.len();
    for _ in 0..8 {
        engine.process_key(mojia_ime_core::keys::NEXT, 0, true);
    }
    seen = engine.candidate_strings().len();
    assert!(seen > window, "paging extended the window, got {seen}");

    // The highlighted candidate moved into the pages beyond the window.
    assert!(engine.selected_candidate_index() >= window);
}

#[test]
#[ignore = "needs a deployed dictionary; run with --ignored --nocapture"]
fn composition_latency() {
    let Some(mut engine) = deployed_engine(&Config::default()) else {
        eprintln!("no deployed dictionary; run `mojia-ime-cli deploy` first");
        return;
    };

    println!(
        "{:>22}  {:>10}  {:>10}  {:>6}",
        "input", "p50", "mean", "cands"
    );
    // The conversion filter costs one table lookup per candidate, so measure
    // it both off and on: it must not change the keystroke budget.
    for emoji in [false, true] {
        println!("--- emoji {}", if emoji { "on" } else { "off" });
        engine.context_mut().set_option("emoji", emoji);
        for input in INPUTS {
            // Warm up the syllable graph and the dictionary pages.
            engine.compose_input(input);

            let rounds = 200;
            let mut samples = Vec::with_capacity(rounds);
            let mut count = 0;
            for _ in 0..rounds {
                let started = Instant::now();
                let snapshot = engine.compose_input(input);
                samples.push(started.elapsed());
                count = snapshot.candidates.len();
            }
            samples.sort();
            let p50: Duration = samples[samples.len() / 2];
            let mean = samples.iter().sum::<Duration>() / rounds as u32;
            println!(
                "{:>22}  {:>8.2}ms  {:>8.2}ms  {:>6}",
                input,
                p50.as_secs_f64() * 1e3,
                mean.as_secs_f64() * 1e3,
                count
            );
        }
    }
}
