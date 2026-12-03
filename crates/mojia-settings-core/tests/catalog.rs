//! 键目录的不变式：这些断言比任何一个 UI 测试都值钱。
//!
//! 它们拦住的是"看起来能用其实没用"和"加了键但忘了归到某个 pane"这类问题，
//! 也就是 docs/22 §2.3 的"不许有摆设开关"。

use mojia_settings_core::catalog;
use mojia_settings_core::panes;
use mojia_settings_core::Backend;

#[test]
fn every_key_belongs_to_a_real_pane_and_section() {
    for key in catalog::keys() {
        let pane = panes::pane(key.pane)
            .unwrap_or_else(|| panic!("{}: pane「{}」不存在", key.id, key.pane));
        assert!(
            panes::section(key.pane, key.section).is_some(),
            "{}: {}/{} 这个 section 不存在（pane 的 sections: {:?}）",
            key.id,
            key.pane,
            key.section,
            pane.sections.iter().map(|s| s.id).collect::<Vec<_>>()
        );
    }
}

#[test]
fn every_key_is_applied_by_someone() {
    for key in catalog::keys() {
        assert!(
            !key.applied_by.is_empty(),
            "{} 没有 applied_by —— 改了也没人用，这就是摆设开关",
            key.id
        );
    }
}

#[test]
fn every_key_has_bilingual_metadata_and_keywords() {
    for key in catalog::keys() {
        assert!(!key.title_zh.is_empty(), "{} 缺中文标题", key.id);
        assert!(!key.title_en.is_empty(), "{} 缺英文标题", key.id);
        assert!(!key.subtitle_zh.is_empty(), "{} 缺中文副标题", key.id);
        assert!(!key.subtitle_en.is_empty(), "{} 缺英文副标题", key.id);
        assert!(!key.keywords.is_empty(), "{} 没有搜索关键词", key.id);
    }
}

#[test]
fn key_ids_are_prefixed_with_their_pane() {
    for key in catalog::keys() {
        assert!(
            key.id.starts_with(&format!("{}.", key.pane)),
            "{} 不符合 <pane>.<name> 命名（深链接靠它）",
            key.id
        );
    }
}

#[test]
fn gsettings_keys_have_schema_and_key() {
    for key in catalog::keys() {
        if key.backend == Backend::Gsettings {
            assert!(!key.schema.is_empty(), "{} 缺 schema", key.id);
            assert!(!key.key.is_empty(), "{} 缺 key", key.id);
            assert!(
                key.schema.contains('.'),
                "{} 的 schema 看起来不像 GSettings schema：{}",
                key.id,
                key.schema
            );
        }
    }
}

#[test]
fn defaults_pass_their_own_validation() {
    let errors = catalog::validate_defaults();
    assert!(errors.is_empty(), "默认值不合法：{errors:?}");
}

#[test]
fn enum_defaults_are_choices() {
    for key in catalog::keys() {
        if let Some(values) = key.value.enum_values() {
            let default = key.default_value();
            let default = default.as_str().expect("枚举默认值必须是字符串");
            assert!(values.contains(&default), "{} 的默认值 {default} 不在枚举里", key.id);
        }
    }
}

#[test]
fn no_key_is_declared_twice_per_pane() {
    for pane in panes::panes() {
        let ids: Vec<&str> = catalog::by_pane(pane.id).iter().map(|k| k.id).collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "{} 有重复键", pane.id);
    }
}

#[test]
fn empty_sections_must_be_declared_info_only() {
    // 空 section 在 UI 上就是一张只有标题的空卡片——除非它明说是纯信息段。
    for pane in panes::panes() {
        for section in pane.sections {
            let has_keys = !catalog::by_section(pane.id, section.id).is_empty();
            if section.info_only {
                continue;
            }
            assert!(has_keys, "{}/{} 标成可配置却是空 section", pane.id, section.id);
        }
    }

    // 反过来：有键的 section 不该标成 info_only（否则测试会漏掉它）
    for key in catalog::keys() {
        let section = panes::section(key.pane, key.section)
            .unwrap_or_else(|| panic!("{} 的 section 不存在", key.id));
        assert!(!section.info_only, "{} 落在 info_only 的 section 里", key.id);
    }
}

#[test]
fn pane_ids_are_ascii_slugs() {
    for pane in panes::panes() {
        assert!(
            pane.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "pane id 只允许小写字母、数字和连字符（深链接/命令行参数）：{}",
            pane.id
        );
    }
}
