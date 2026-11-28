//! 动态工作区。
//!
//! GNOME 的语义：末尾永远保留一个空工作区；空工作区自动回收；
//! 至少两个工作区（一个在用 + 一个空的）。

/// 动态工作区集合。M1 里每个输出一组（见 docs/01-analysis.md DR-7）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspaces {
    count: usize,
    active: usize,
}

impl Default for Workspaces {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspaces {
    /// 最少工作区数量（GNOME 也至少给两个）
    pub const MIN_COUNT: usize = 2;

    pub fn new() -> Self {
        Workspaces {
            count: Self::MIN_COUNT,
            active: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn contains(&self, index: usize) -> bool {
        index < self.count
    }

    /// 切换到指定工作区。返回是否真的切换了。
    pub fn switch_to(&mut self, index: usize) -> bool {
        if index == self.active || !self.contains(index) {
            return false;
        }
        self.active = index;
        true
    }

    /// 下一个工作区（循环）
    pub fn switch_next(&mut self) -> bool {
        let target = (self.active + 1) % self.count;
        self.switch_to(target)
    }

    /// 上一个工作区（循环）
    pub fn switch_prev(&mut self) -> bool {
        let target = (self.active + self.count - 1) % self.count;
        self.switch_to(target)
    }

    /// 把窗口移到指定工作区（不改变当前工作区），返回目标索引。
    ///
    /// 若目标超出范围会先扩容——GNOME 里把窗口拖到"新工作区"就是这种效果。
    pub fn ensure(&mut self, index: usize) {
        if index >= self.count {
            self.count = index + 1;
        }
    }

    /// 依据"最后一个有窗口的工作区"重整数量。
    ///
    /// - 末尾始终保留一个空工作区
    /// - 回收末尾多余的空工作区
    /// - 当前工作区越界时夹紧
    pub fn normalize(&mut self, last_occupied: Option<usize>) {
        let needed = last_occupied
            .map(|last| last + 2)
            .unwrap_or(Self::MIN_COUNT)
            .max(Self::MIN_COUNT);
        self.count = needed;
        if self.active >= self.count {
            self.active = self.count - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_two() {
        let ws = Workspaces::new();
        assert_eq!(ws.count(), 2);
        assert_eq!(ws.active(), 0);
    }

    #[test]
    fn normalize_keeps_one_empty_at_end() {
        let mut ws = Workspaces::new();

        // 只有工作区 0 有窗口 → 仍然两个（0 在用、1 空着）
        ws.normalize(Some(0));
        assert_eq!(ws.count(), 2);

        // 工作区 2 有窗口 → 需要 0,1,2 + 一个空的 = 4
        ws.normalize(Some(2));
        assert_eq!(ws.count(), 4);

        // 窗口都关掉后回落到 2 个
        ws.normalize(None);
        assert_eq!(ws.count(), 2);
    }

    #[test]
    fn normalize_clamps_active() {
        let mut ws = Workspaces::new();
        ws.switch_to(1);
        assert!(!ws.switch_to(1), "已经在 1");
        ws.normalize(Some(3));
        assert_eq!(ws.count(), 5);
        ws.switch_to(4);
        ws.normalize(None);
        assert_eq!(ws.active(), 1, "越界时夹到最后一个");
    }

    #[test]
    fn cycling_wraps() {
        let mut ws = Workspaces::new();
        assert!(ws.switch_next());
        assert_eq!(ws.active(), 1);
        assert!(ws.switch_next());
        assert_eq!(ws.active(), 0, "循环回到第一个");
        assert!(ws.switch_prev());
        assert_eq!(ws.active(), 1);
    }

    #[test]
    fn switch_out_of_range_is_rejected() {
        let mut ws = Workspaces::new();
        assert!(!ws.switch_to(9));
        assert_eq!(ws.active(), 0);
    }

    #[test]
    fn ensure_grows_for_move_requests() {
        let mut ws = Workspaces::new();
        ws.ensure(4);
        assert_eq!(ws.count(), 5);
        assert!(ws.contains(4));
    }
}
