//! 标签休眠（discard）：把"很久没看"的标签页内存放掉，点回去再重建。
//!
//! 这里只做**策略**（该丢谁），不做动作；真正的 `WebView` 销毁/重建在引擎里。
//!
//! 几条硬规则（都有测试）：
//!
//! 1. **当前标签永不丢**（`keep`）；
//! 2. **固定标签、正在出声的标签、分屏里的标签永不丢** —— 丢了会出"没声音了""分屏空了"这种事；
//! 3. 越久没看越先丢（`recency` 越大越旧）；
//! 4. `limit == 0` 表示不限制。

/// 一个还活着的标签（UI 侧把状态投影成这个）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveTab {
    pub id: u64,
    /// 越大越久没用（和 `tabsearch` 的语义一致）
    pub recency: u32,
    pub pinned: bool,
    pub playing_audio: bool,
    pub in_split: bool,
}

impl LiveTab {
    pub fn new(id: u64, recency: u32) -> Self {
        Self {
            id,
            recency,
            pinned: false,
            playing_audio: false,
            in_split: false,
        }
    }

    /// 能不能被丢弃（除 `keep` 之外的硬规则）
    pub fn discardable(&self) -> bool {
        !self.pinned && !self.playing_audio && !self.in_split
    }
}

/// 返回这一轮应该休眠的标签（按"先丢谁"排序）
pub fn plan(live: &[LiveTab], limit: usize, keep: u64) -> Vec<u64> {
    if limit == 0 || live.len() <= limit {
        return Vec::new();
    }
    let mut victims: Vec<&LiveTab> = live
        .iter()
        .filter(|tab| tab.id != keep && tab.discardable())
        .collect();
    // 越旧越先丢
    victims.sort_by(|a, b| b.recency.cmp(&a.recency).then(a.id.cmp(&b.id)));

    let excess = live.len() - limit;
    victims.into_iter().take(excess).map(|tab| tab.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, recency: u32) -> LiveTab {
        LiveTab::new(id, recency)
    }

    #[test]
    fn no_limit_means_no_discard() {
        let live = vec![tab(1, 0), tab(2, 9)];
        assert!(plan(&live, 0, 1).is_empty());
    }

    #[test]
    fn under_limit_is_noop() {
        let live = vec![tab(1, 0), tab(2, 1)];
        assert!(plan(&live, 2, 1).is_empty());
        assert!(plan(&live, 5, 1).is_empty());
    }

    #[test]
    fn discards_the_oldest_beyond_limit() {
        let live = vec![tab(1, 0), tab(2, 7), tab(3, 3), tab(4, 9)];
        // 4 个标签、上限 2 → 丢最旧的 2 个：recency 9 (id 4) 和 7 (id 2)
        assert_eq!(plan(&live, 2, 1), vec![4, 2]);
    }

    #[test]
    fn keeps_active_tab_even_if_it_is_the_oldest() {
        let live = vec![tab(1, 99), tab(2, 5), tab(3, 1)];
        let victims = plan(&live, 1, 1);
        assert!(!victims.contains(&1), "{victims:?}");
    }

    #[test]
    fn never_discards_pinned_audio_or_split() {
        let mut pinned = tab(2, 50);
        pinned.pinned = true;
        let mut audio = tab(3, 40);
        audio.playing_audio = true;
        let mut split = tab(4, 30);
        split.in_split = true;

        let live = vec![tab(1, 0), pinned, audio, split];
        assert!(plan(&live, 1, 1).is_empty(), "只有三类受保护的标签，不该丢任何东西");
    }

    #[test]
    fn still_discards_old_ones_when_protected_exist() {
        let mut pinned = tab(9, 100);
        pinned.pinned = true;
        let live = vec![tab(1, 0), tab(2, 20), tab(3, 10), pinned];
        // 上限 2：4 个标签 → 丢 2 个，但 9 受保护，所以丢最旧的 2 和 3
        assert_eq!(plan(&live, 2, 1), vec![2, 3]);
    }

    #[test]
    fn stable_order_when_equal_recency() {
        let live = vec![tab(5, 3), tab(2, 3), tab(1, 0)];
        assert_eq!(plan(&live, 1, 1), vec![2, 5]);
    }
}
