//! Sentence-composition baseline.
//!
//! These are the sentences rime-ice (librime 1.10, no language model) gets
//! right, plus the ones it gets wrong. They pin down the composer while the
//! scoring is being tuned (C0) and when a language model is added (C1): a row
//! marked `IMPROVE` is a wrong answer we expect C1 to fix, everything else
//! must not regress.

use yunshu_config::Config;
use yunshu_core::PinyinEngine;
use yunshu_engine::dict;
use yunshu_engine::ibus::engine::schema_from_config;

/// (input, expected first candidate, whether the expectation is a known error)
const BASELINE: &[(&str, &str, bool)] = &[
    ("nihaozaishanghai", "你好在上海", false),
    ("jintiantianqihenhao", "今天天气很好", false),
    ("woshiyigexuesheng", "我是一个学生", false),
    ("zhonghuarenmingongheguo", "中华人民共和国", false),
    ("womenyiqiqukankexue", "我们一起去看科学", false),
    ("jintianshiwo", "今天是我", false),
    ("shanghaishizhongguodeyibufen", "上海市中国的一部分", false),
    ("wobuzhidao", "我不知道", false),
    ("nimenhaoma", "你们好吗", false),
    ("zhegeshoujizhenhao", "这个手机真好", false),
    ("mingniangzaijian", "明娘再见", false),
    ("xiexienidebangzhu", "谢谢你的帮助", false),
    ("qingwenxishoujianzaina", "请问洗手间在那", false),
    ("jintianwanshangyoukongma", "今天晚上有空吗", false),
    ("tashizhongguoren", "他是中国人", false),
    // Known errors: a language model should turn these into 明天的微信,
    // 我们明天再一起去吃饭吧 and 他说明天回北京.
    ("mingtiandeweix", "明天的我", true),
    (
        "womenmingtianzaiyiqiquchifanba",
        "我们明天在一起去吃饭吧",
        true,
    ),
    ("tashuomingtianhuilaibeijing", "他说明天回来北京", true),
    (
        "jintianwanshangwomenyongqiuzoule",
        "今天晚上我们用球走了",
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
    if let Ok(penalty) = std::env::var("YUNSHU_TEST_WORD_PENALTY") {
        if let Ok(penalty) = penalty.parse::<f64>() {
            schema.translator_options.word_penalty = penalty;
        }
    }
    let mut engine = PinyinEngine::with_dictionaries_shared(dictionaries, schema);

    let mut failures = Vec::new();
    for (input, expected, known_error) in BASELINE {
        let snapshot = engine.compose_input(input);
        let head = snapshot
            .candidates
            .first()
            .map(|(text, _)| text.as_str())
            .unwrap_or("<none>");
        if head != *expected {
            let note = if *known_error { " (known error)" } else { "" };
            failures.push(format!("{input}: got {head}, baseline {expected}{note}"));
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
