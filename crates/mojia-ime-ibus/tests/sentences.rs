//! Sentence-composition baseline.
//!
//! These are the sentences rime-ice (librime 1.10, no language model) gets
//! right, plus the ones it gets wrong. They pin down the composer while the
//! scoring is tuned (C0) and while a language model is added (C1): rows
//! marked `known_error` are answers the bigram model does not fix yet,
//! everything else must not regress.
//!
//! The expectations are for the default configuration, i.e. with
//! `grammar.bin` loaded when it exists (see `mojia-ime-cli grammar build`).

use std::sync::{Arc, Mutex, RwLock};

use mojia_ime_config::Config;
use mojia_ime_core::dict::user_dictionary::UserDictionary;
use mojia_ime_core::gear::PersonalGrammar;
use mojia_ime_core::PinyinEngine;
use mojia_ime_ibus::dict;
use mojia_ime_ibus::ibus::engine::schema_from_config;

/// (input, expected first candidate, expectation without a language model,
/// whether the expectation is a known error)
///
/// The third field only differs for the rows the bigram model changes; without
/// `grammar.bin` those fall back to the dictionary's answer, which rime-ice
/// also produces.
const BASELINE: &[(&str, &str, Option<&str>, bool)] = &[
    ("nihaozaishanghai", "你好在上海", None, false),
    ("jintiantianqihenhao", "今天天气很好", None, false),
    ("woshiyigexuesheng", "我是一个学生", None, false),
    ("zhonghuarenmingongheguo", "中华人民共和国", None, false),
    ("womenyiqiqukankexue", "我们一起去看科学", None, false),
    ("jintianshiwo", "今天是我", None, false),
    (
        "shanghaishizhongguodeyibufen",
        "上海市中国的一部分",
        None,
        false,
    ),
    ("wobuzhidao", "我不知道", None, false),
    ("nimenhaoma", "你们好吗", None, false),
    ("zhegeshoujizhenhao", "这个手机真好", None, false),
    // A made-up name; the bigram model prefers 名, the dictionary 明. Both are
    // nonsense, so this row only records that the model is active.
    ("mingniangzaijian", "名娘再见", Some("明娘再见"), false),
    ("xiexienidebangzhu", "谢谢你的帮助", None, false),
    // rime-ice answers 在那; the bigram model knows 在哪 from `essay.txt`.
    (
        "qingwenxishoujianzaina",
        "请问洗手间在哪",
        Some("请问洗手间在那"),
        false,
    ),
    ("jintianwanshangyoukongma", "今天晚上有空吗", None, false),
    ("tashizhongguoren", "他是中国人", None, false),
    // Known errors: a language model should turn these into 明天的微信,
    // 我们明天再一起去吃饭吧 and 他说明天回北京.
    ("mingtiandeweix", "明天的我", None, true),
    (
        "womenmingtianzaiyiqiquchifanba",
        "我们明天在一起去吃饭吧",
        None,
        true,
    ),
    (
        "tashuomingtianhuilaibeijing",
        "他说明天回来北京",
        None,
        true,
    ),
    (
        "jintianwanshangwomenyongqiuzoule",
        "今天晚上我们用球走了",
        None,
        true,
    ),
];

#[test]
#[ignore = "needs a deployed dictionary"]
fn sentence_baseline() {
    let config = Config::default();
    let dir = dict::data_dir();
    let dictionaries = dict::load_set(&dir, &config).expect("no deployed dictionary");
    let mut schema = schema_from_config(&config);
    if let Ok(penalty) = std::env::var("MOJIA_TEST_WORD_PENALTY") {
        if let Ok(penalty) = penalty.parse::<f64>() {
            schema.translator_options.word_penalty = penalty;
        }
    }
    let mut engine = PinyinEngine::with_dictionaries_shared(dictionaries, schema);

    let language_model = mojia_ime_core::resource::shared_bigram_grammar().is_some();
    if !language_model {
        eprintln!("no grammar.bin; expecting the dictionary-only answers");
    }

    let mut failures = Vec::new();
    for (input, expected, expected_without_lm, known_error) in BASELINE {
        let want: &str = if language_model {
            *expected
        } else {
            expected_without_lm.unwrap_or(*expected)
        };
        let snapshot = engine.compose_input(input);
        let head = snapshot
            .candidates
            .first()
            .map(|(text, _)| text.as_str())
            .unwrap_or("<none>");
        if head != want {
            let note = if *known_error { " (known error)" } else { "" };
            failures.push(format!("{input}: got {head}, baseline {want}{note}"));
        }
    }

    // Known errors are part of the baseline: they pin what the composer does
    // today so a future change is a deliberate one.
    assert!(
        failures.is_empty(),
        "sentence composition drifted:\n{}",
        failures.join("\n")
    );
}

/// Commit `input`'s candidate whose text is `want`, the way a user would.
fn commit_candidate(engine: &mut PinyinEngine, input: &str, want: &str) {
    let snapshot = engine.compose_input(input);
    let index = snapshot
        .candidates
        .iter()
        .position(|(text, _)| text == want)
        .unwrap_or_else(|| {
            panic!(
                "{want:?} is not among the candidates for {input:?}: {:?}",
                snapshot
                    .candidates
                    .iter()
                    .map(|(t, _)| t.clone())
                    .collect::<Vec<_>>()
            )
        });
    let action = engine.choose_candidate(index);
    assert!(
        matches!(action, mojia_ime_core::KeyAction::Commit(_)),
        "{want:?} was not committed"
    );
}

/// The personal n-gram re-ranks the next input.
///
/// After 明天, `zai` means 再 far more often than 在; the model learns that
/// from the user's own commits and the candidate list follows.
#[test]
#[ignore = "needs a deployed dictionary"]
fn personal_pairs_rerank_the_next_input() {
    let config = Config::default();
    let dir = dict::data_dir();
    let dictionaries = dict::load_set(&dir, &config).expect("no deployed dictionary");
    let mut engine =
        PinyinEngine::with_dictionaries_shared(dictionaries, schema_from_config(&config));
    engine.set_user_dictionary(Arc::new(RwLock::new(UserDictionary::in_memory())));

    let rank = |engine: &mut PinyinEngine, input: &str, want: &str| -> Option<usize> {
        engine
            .compose_input(input)
            .candidates
            .iter()
            .position(|(text, _)| text == want)
    };

    // Without history 在 comes first, as the most frequent reading.
    let before = engine
        .compose_input("zai")
        .candidates
        .first()
        .map(|(text, _)| text.clone())
        .unwrap_or_default();
    assert_eq!(before, "在");

    let model = Arc::new(Mutex::new(PersonalGrammar::in_memory()));
    engine.set_personal_grammar(Arc::clone(&model));

    // The user types 明天再 a few times.
    for _ in 0..3 {
        commit_candidate(&mut engine, "mingtian", "明天");
        commit_candidate(&mut engine, "zai", "再");
    }
    {
        let model = model.lock().unwrap();
        assert!(model.score("明天", "再") > 0.0);
    }

    // The context is what was committed *last*: commit 明天 again, then look
    // at what `zai` offers.
    commit_candidate(&mut engine, "mingtian", "明天");
    let zai = rank(&mut engine, "zai", "再").expect("再 is a candidate");
    let zai_plain = rank(&mut engine, "zai", "在").expect("在 is a candidate");
    assert!(
        zai < zai_plain,
        "再 ({zai}) should now come before 在 ({zai_plain})"
    );
}
