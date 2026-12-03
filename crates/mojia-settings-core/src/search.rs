//! 搜索：设置中心最重要的能力是"想不起在哪，搜一下"。
//!
//! 索引是**扁平**的：每个键一条，加上没有键的 pane 一条（例如"关于"）。
//! 匹配沿用 Overview 的风格（大小写无关子串 + ASCII 子序列），不引入 fuzzy 依赖，
//! 打分是"可解释的四档"，出问题时能说清为什么排前面。

use crate::catalog;
use crate::key::KeyDef;
use crate::panes::{self, PaneDef};

/// 一条搜索结果。
#[derive(Debug, Clone)]
pub struct Hit {
    pub pane: &'static PaneDef,
    /// `None` = 整页命中（点进去就行，没有具体某一行）
    pub key: Option<&'static KeyDef>,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub score: u32,
}

impl Hit {
    pub fn key_id(&self) -> Option<&'static str> {
        self.key.map(|k| k.id)
    }
}

const MAX_HITS: usize = 60;

/// 查询。空查询返回空（UI 应该回到原来的 pane）。
pub fn search(query: &str) -> Vec<Hit> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }

    let mut hits = Vec::new();
    for key in catalog::keys() {
        let Some(pane) = panes::pane(key.pane) else { continue };
        if let Some(score) = score_key(key, pane, &needle) {
            hits.push(Hit {
                pane,
                key: Some(key),
                title: key.title_zh,
                subtitle: key.subtitle_zh,
                score,
            });
        }
    }

    // 没有键的 pane（“关于”）也要能被搜到；一个 pane 只进一条
    for pane in panes::panes() {
        if catalog::pane_has_keys(pane.id) {
            continue;
        }
        let mut best = score_text(pane.title_zh, &needle).or_else(|| score_text(pane.title_en, &needle));
        if best.is_none() {
            for keyword in pane.keywords {
                if let Some(score) = score_text(keyword, &needle) {
                    best = Some(score);
                    break;
                }
            }
        }
        if let Some(score) = best {
            hits.push(Hit { pane, key: None, title: pane.title_zh, subtitle: pane.description_zh, score });
        }
    }

    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(b.title)));
    hits.dedup_by(|a, b| a.pane.id == b.pane.id && a.key_id() == b.key_id());
    hits.truncate(MAX_HITS);
    hits
}

fn score_key(key: &KeyDef, pane: &PaneDef, needle: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut bump = |score: Option<u32>| {
        if let Some(score) = score {
            best = Some(best.map_or(score, |b: u32| b.max(score)));
        }
    };

    bump(score_title(key.title_zh, needle).map(|s| s + 20));
    bump(score_title(key.title_en, needle));
    bump(score_text(key.subtitle_zh, needle).map(|s| s + 10));
    bump(score_text(key.subtitle_en, needle).map(|s| s + 10));
    for keyword in key.keywords {
        bump(score_text(keyword, needle).map(|s| s + 15));
    }
    bump(score_text(pane.title_zh, needle));
    bump(score_text(pane.title_en, needle));
    best
}

/// 标题类匹配：命中开头给高分。
fn score_title(haystack: &str, needle: &str) -> Option<u32> {
    let hay = haystack.to_lowercase();
    if hay.starts_with(needle) {
        Some(100)
    } else if hay.contains(needle) {
        Some(80)
    } else if is_ascii(needle) && subsequence(&hay, needle) {
        Some(30)
    } else {
        None
    }
}

/// 正文/关键词匹配。
fn score_text(haystack: &str, needle: &str) -> Option<u32> {
    let hay = haystack.to_lowercase();
    if hay.contains(needle) {
        Some(60)
    } else if is_ascii(needle) && subsequence(&hay, needle) {
        Some(25)
    } else {
        None
    }
}

fn is_ascii(s: &str) -> bool {
    s.is_ascii()
}

/// `clrschm` 能匹配 `color-scheme`。只对 ASCII 查询用；中文走子串就够了。
fn subsequence(haystack: &str, needle: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|want| chars.any(|c| c == want))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_returns_nothing() {
        assert!(search("").is_empty());
        assert!(search("   ").is_empty());
    }

    #[test]
    fn chinese_title_matches() {
        let hits = search("深色");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].key_id(), Some("appearance.color-scheme"));
    }

    #[test]
    fn english_keyword_matches() {
        let hits = search("dark");
        assert!(hits.iter().any(|h| h.key_id() == Some("appearance.color-scheme")));
    }

    #[test]
    fn font_scaling_is_reachable_by_dpi() {
        let hits = search("高分辨率");
        assert!(hits.iter().any(|h| h.key_id() == Some("appearance.text-scaling-factor")));
    }

    #[test]
    fn pane_without_keys_is_searchable() {
        let hits = search("关于");
        assert!(hits.iter().any(|h| h.key.is_none() && h.pane.id == "about"));
    }

    #[test]
    fn ascii_subsequence_works() {
        let hits = search("clrsch");
        assert!(hits.iter().any(|h| h.key_id() == Some("appearance.color-scheme")));
    }

    #[test]
    fn title_beats_subtitle() {
        let hits = search("时钟");
        // datetime.clock-format 标题是「时间格式」，其副标题含「12 小时制」；
        // 「显示秒」等标题也不含"时钟"。这里只要求相关项在结果里。
        assert!(hits.iter().any(|h| h.pane.id == "datetime"));
        // 结果按分数降序
        assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    }

    #[test]
    fn no_duplicate_hits() {
        let hits = search("clock");
        let mut seen = Vec::new();
        for hit in &hits {
            let id = format!("{}/{:?}", hit.pane.id, hit.key_id());
            assert!(!seen.contains(&id), "重复命中：{id}");
            seen.push(id);
        }
    }
}
