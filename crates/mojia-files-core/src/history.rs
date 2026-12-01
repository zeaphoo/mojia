//! 前进 / 后退栈。
//!
//! 语义按 Nautilus：**打开同一目录不入栈**（否则"刷新/重新打开"会把后退键变成
//! "撤销刷新"）；后退后再前进会截断 forward。

use crate::location::Location;

/// 有容量上限的历史。
#[derive(Debug, Clone)]
pub struct History {
    back: Vec<Location>,
    forward: Vec<Location>,
    current: Option<Location>,
    capacity: usize,
}

impl History {
    /// `capacity` 是后退栈的最大长度（超了丢最旧的）。
    pub fn new(capacity: usize) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            current: None,
            capacity: capacity.max(1),
        }
    }

    /// 记录一个新的当前位置。
    pub fn push(&mut self, location: Location) {
        if self.current.as_ref() == Some(&location) {
            return;
        }
        if let Some(previous) = self.current.take() {
            self.back.push(previous);
            if self.back.len() > self.capacity {
                self.back.remove(0);
            }
        }
        self.forward.clear();
        self.current = Some(location);
    }

    /// 后退一步；没有可退的返回 `None`。
    pub fn back(&mut self) -> Option<Location> {
        let previous = self.back.pop()?;
        if let Some(current) = self.current.take() {
            self.forward.push(current);
        }
        self.current = Some(previous.clone());
        Some(previous)
    }

    /// 前进一步。
    pub fn forward(&mut self) -> Option<Location> {
        let next = self.forward.pop()?;
        if let Some(current) = self.current.take() {
            self.back.push(current);
        }
        self.current = Some(next.clone());
        Some(next)
    }

    /// 当前地址。
    pub fn current(&self) -> Option<&Location> {
        self.current.as_ref()
    }

    /// 能否后退。
    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// 能否前进。
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn loc(path: &str) -> Location {
        Location::for_path(Path::new(path))
    }

    #[test]
    fn push_back_forward() {
        let mut history = History::new(8);
        history.push(loc("/a"));
        history.push(loc("/b"));
        assert!(history.can_back());
        assert!(!history.can_forward());
        assert_eq!(
            history.back().map(|l| l.name().to_string()),
            Some("a".into())
        );
        assert!(history.can_forward());
        assert_eq!(
            history.forward().map(|l| l.name().to_string()),
            Some("b".into())
        );
    }

    #[test]
    fn pushing_after_back_drops_forward() {
        let mut history = History::new(8);
        history.push(loc("/a"));
        history.push(loc("/b"));
        let _ = history.back();
        history.push(loc("/c"));
        assert!(!history.can_forward());
    }

    #[test]
    fn same_location_does_not_pile_up() {
        let mut history = History::new(8);
        history.push(loc("/a"));
        history.push(loc("/a"));
        assert!(!history.can_back());
        assert_eq!(history.back(), None);
    }

    #[test]
    fn capacity_drops_the_oldest() {
        let mut history = History::new(1);
        for path in ["/a", "/b", "/c"] {
            history.push(loc(path));
        }
        // 最旧的 /a 被挤掉：只剩一步可退
        assert_eq!(
            history.back().map(|l| l.name().to_string()),
            Some("b".into())
        );
        assert_eq!(history.back(), None);
    }
}
