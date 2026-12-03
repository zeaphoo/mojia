//! 地址栏补全：已开标签 / 书签 / 历史 / 搜索引擎。
//!
//! 打分故意做成"可解释的四档"（不是黑盒 fuzzy）：
//!
//! | 匹配 | 基础分 |
//! |---|---|
//! | URL 或标题以查询词**开头** | 100 |
//! | 包含**连续子串** | 70 |
//! | **子序列**（`gh` → `GitHub`） | 40 |
//!
//! 再按来源加权：已开标签 +30、书签 +20、历史 +0；同一来源内"越短越靠前"（更精确）。

use crate::tabsearch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 用户敲的这一串本身就是地址（优先级最高：Enter 应该导航，而不是搜索）
    Url,
    Tab,
    Bookmark,
    History,
    Search,
}

impl Kind {
    pub fn weight(self) -> i32 {
        match self {
            Self::Url => 200,
            Self::Tab => 30,
            Self::Bookmark => 20,
            Self::History => 0,
            // 搜索建议永远排最后：用户输入 URL 时不该被搜索词盖住
            Self::Search => -1000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Url => "访问",
            Self::Tab => "标签",
            Self::Bookmark => "书签",
            Self::History => "历史",
            Self::Search => "搜索",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub kind: Kind,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    pub title: String,
    pub url: String,
    pub score: i32,
}

impl Candidate {
    pub fn new(kind: Kind, title: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            url: url.into(),
        }
    }
}

/// `max` = 最多返回几条（UI 下拉框大概能放 8 条）
pub fn rank(query: &str, candidates: &[Candidate], max: usize) -> Vec<Suggestion> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle = query.to_lowercase();

    let mut hits: Vec<Suggestion> = candidates
        .iter()
        .filter_map(|candidate| {
            let score = score(&needle, candidate)? + candidate.kind.weight();
            Some(Suggestion {
                kind: candidate.kind,
                title: if candidate.title.trim().is_empty() {
                    candidate.url.clone()
                } else {
                    candidate.title.clone()
                },
                url: candidate.url.clone(),
                score,
            })
        })
        .collect();

    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.url.len().cmp(&b.url.len())));
    hits.dedup_by(|a, b| a.url == b.url);
    hits.truncate(max);
    hits
}

fn score(query: &str, candidate: &Candidate) -> Option<i32> {
    let title = candidate.title.to_lowercase();
    let url = candidate.url.to_lowercase();

    let mut best: Option<i32> = None;
    for haystack in [&url, &title] {
        let score = if haystack.starts_with(query) {
            100
        } else if haystack.contains(query) {
            70
        } else if tabsearch::is_subsequence(query, haystack) {
            40
        } else {
            continue;
        };
        best = Some(best.map_or(score, |b: i32| b.max(score)));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates() -> Vec<Candidate> {
        vec![
            Candidate::new(Kind::Tab, "GitHub", "https://github.com/mojia"),
            Candidate::new(Kind::Bookmark, "Rust 官网", "https://www.rust-lang.org/"),
            Candidate::new(Kind::History, "Rust Book", "https://doc.rust-lang.org/book/"),
            Candidate::new(Kind::History, "example", "https://example.com/"),
        ]
    }

    #[test]
    fn empty_query_has_no_suggestions() {
        assert!(rank("", &candidates(), 8).is_empty());
    }

    #[test]
    fn prefix_beats_substring_beats_subsequence() {
        let hits = rank("rust", &candidates(), 8);
        assert_eq!(hits.len(), 2, "{hits:?}");
        // URL 里 `rust-lang` 与 `doc.rust-lang` 都是子串；书签权重更高
        assert_eq!(hits[0].kind, Kind::Bookmark);
    }

    #[test]
    fn tab_weight_wins_on_ties() {
        let cands = vec![
            Candidate::new(Kind::History, "x", "https://ex.com/"),
            Candidate::new(Kind::Tab, "x", "https://ey.com/"),
        ];
        let hits = rank("x", &cands, 8);
        assert_eq!(hits[0].kind, Kind::Tab);
    }

    #[test]
    fn subsequence_matches() {
        let hits = rank("ghb", &candidates(), 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://github.com/mojia");
    }

    #[test]
    fn dedupes_same_url_and_limits() {
        let cands = vec![
            Candidate::new(Kind::Tab, "A", "https://a.b/"),
            Candidate::new(Kind::Bookmark, "A", "https://a.b/"),
            Candidate::new(Kind::History, "A", "https://a.b/"),
        ];
        assert_eq!(rank("a", &cands, 8).len(), 1);

        let many: Vec<Candidate> = (0..20)
            .map(|i| Candidate::new(Kind::History, format!("a{i}"), format!("https://a{i}.b/")))
            .collect();
        assert_eq!(rank("a", &many, 5).len(), 5);
    }

    #[test]
    fn kind_labels() {
        assert_eq!(Kind::Url.label(), "访问");
        assert_eq!(Kind::Tab.label(), "标签");
        assert_eq!(Kind::Search.label(), "搜索");
    }

    #[test]
    fn url_kind_wins_over_everything() {
        let cands = vec![
            Candidate::new(Kind::Tab, "127.0.0.1", "http://127.0.0.1:8123/file.bin"),
            Candidate::new(Kind::Url, "访问", "http://127.0.0.1:8123/file.bin"),
        ];
        let hits = rank("http://127.0.0.1:8123/file.bin", &cands, 8);
        assert_eq!(hits[0].kind, Kind::Url);
    }
}
