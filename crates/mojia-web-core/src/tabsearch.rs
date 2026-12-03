//! 标签搜索（`Ctrl+Shift+E`）：在"打开的标签"里找东西。
//!
//! 打分规则（故意简单、可解释、可测）：
//!
//! 1. 标题/URL 里出现**连续子串** → 120 分起，越靠前越高；
//! 2. 否则做**子序列**匹配（`gh` 能匹配 `GitHub`）→ 60 分起，跨度越小分越高；
//! 3. 再按"最近用过"加一点分（`recency` 0..=20），保证同样匹配时最近的在上面。
//!
//! 命中为空时返回**全部**标签（按 recency 排），这样 `Ctrl+Shift+E` + `↓` + `Enter`
//! 就是"切到上一个标签"，和 Vivaldi/Chrome 的手感一致。

/// 供 UI 传入的最小视图（不让 core 依赖引擎类型）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRef {
    /// 调用方的下标（UI 里就是标签数组下标）
    pub index: usize,
    pub title: String,
    pub url: String,
    /// 0 = 刚用过；越大越久
    pub recency: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub score: i32,
}

pub fn rank(query: &str, tabs: &[TabRef]) -> Vec<Hit> {
    let query = query.trim().to_lowercase();

    let mut hits: Vec<Hit> = tabs
        .iter()
        .filter_map(|tab| {
            let score = if query.is_empty() {
                Some(0)
            } else {
                match_score(&query, tab)
            };
            score.map(|score| Hit {
                index: tab.index,
                score: score - recency_penalty(tab.recency),
            })
        })
        .collect();

    // 分高的在前；同分按 index（显示顺序）稳定排
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
    hits
}

/// 越久没用扣越多（0 → 不扣；20 及以上 → 扣 20）。**只做同分时的排序微调**，
/// 扣分上限远小于"连续子串 vs 子序列"的差值（120 vs 60），不会盖过匹配质量。
fn recency_penalty(recency: u32) -> i32 {
    recency.min(20) as i32
}

fn match_score(query: &str, tab: &TabRef) -> Option<i32> {
    let title = tab.title.to_lowercase();
    let url = tab.url.to_lowercase();

    let mut best: Option<i32> = None;
    for (haystack, weight) in [(&title, 0i32), (&url, -10)] {
        if let Some(pos) = haystack.find(query) {
            // 连续子串：位置越靠前越好（最多扣 30）
            let score = 120 + weight - (pos.min(30) as i32);
            best = Some(best.map_or(score, |b: i32| b.max(score)));
        } else if let Some(score) = subsequence_score(query, haystack) {
            let score = 60 + weight + score;
            best = Some(best.map_or(score, |b: i32| b.max(score)));
        }
    }
    best
}

/// 是否是子序列（`suggest` 也用这个判定）
pub fn is_subsequence(query: &str, haystack: &str) -> bool {
    subsequence_score(query, haystack).is_some()
}

/// 子序列匹配：返回 0..=30 的"紧凑度"加分（跨度越小越高）
fn subsequence_score(query: &str, haystack: &str) -> Option<i32> {
    let mut hay = haystack.char_indices();
    let mut first = None;
    let mut last = 0;
    for qc in query.chars() {
        let mut found = None;
        for (idx, hc) in hay.by_ref() {
            if hc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        if first.is_none() {
            first = Some(idx);
        }
        last = idx;
    }
    let span = last - first.unwrap_or(0);
    let len = haystack.chars().count().max(1);
    // 跨度占整个 haystack 的比例越小越好
    let tightness = 30 - ((span * 30) / len) as i32;
    Some(tightness.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(index: usize, title: &str, url: &str, recency: u32) -> TabRef {
        TabRef {
            index,
            title: title.to_string(),
            url: url.to_string(),
            recency,
        }
    }

    fn tabs() -> Vec<TabRef> {
        vec![
            tab(0, "Example Domain", "https://example.com/", 5),
            tab(1, "GitHub", "https://github.com/mojia", 0),
            tab(2, "起始页", "mojia://start", 9),
            tab(3, "Rust 生命周期", "https://doc.rust-lang.org/book", 2),
        ]
    }

    fn order(query: &str) -> Vec<usize> {
        rank(query, &tabs()).into_iter().map(|h| h.index).collect()
    }

    #[test]
    fn empty_query_returns_everything_most_recent_first() {
        assert_eq!(order(""), vec![1, 3, 0, 2]);
    }

    #[test]
    fn substring_beats_subsequence() {
        let hits = rank("rust", &tabs());
        assert_eq!(hits[0].index, 3, "{hits:?}");
        // URL 里也有 rust → 仍然只有它命中
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn subsequence_works() {
        assert_eq!(order("ghb"), vec![1]);
        assert_eq!(order("exdm"), vec![0]);
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(order("GITHUB"), vec![1]);
    }

    #[test]
    fn url_matches_too() {
        let hits = rank("mojia://", &tabs());
        assert_eq!(hits[0].index, 2);
    }

    #[test]
    fn is_subsequence_helper() {
        assert!(is_subsequence("ghb", "github"));
        assert!(!is_subsequence("ghz", "github"));
    }

    #[test]
    fn no_match_is_empty() {
        assert!(order("zzzzz").is_empty());
    }

    #[test]
    fn recency_breaks_ties() {
        let tabs = vec![
            tab(0, "docs", "https://a/", 18),
            tab(1, "docs", "https://b/", 0),
        ];
        assert_eq!(rank("docs", &tabs)[0].index, 1);
    }

    #[test]
    fn stable_for_equal_scores() {
        let tabs = vec![tab(5, "same", "u1", 3), tab(2, "same", "u2", 3)];
        let hits = rank("same", &tabs);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].score >= hits[1].score);
    }
}
