//! 动态工作区。
//!
//! GNOME 的语义：末尾永远保留一个空工作区；空工作区自动回收；
//! 至少两个工作区（一个在用 + 一个空的）。

/// 动态工作区集合。M1 里每个输出一组（见 docs/01-analysis.md DR-7）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspaces {
    count: usize,
    active: usize,
    /// `Some(n)` = 用户固定了工作区数量（GNOME 的"固定工作区"开关关掉动态模式）；
    /// `None` = 动态（末尾永远留一个空的）
    fixed: Option<usize>,
}

impl Default for Workspaces {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspaces {
    /// 最少工作区数量（GNOME 也至少给两个）
    pub const MIN_COUNT: usize = 2;

    /// 固定工作区数量的上限（GNOME 的 spin 也是到 36，我们收到 12 够用）。
    pub const MAX_COUNT: usize = 12;

    pub fn new() -> Self {
        Workspaces {
            count: Self::MIN_COUNT,
            active: 0,
            fixed: None,
        }
    }

    /// 动态（`None`）还是固定 N 个（`Some(N)`）。
    ///
    /// 固定模式下 [`Workspaces::normalize`] 不再改数量——否则"设了 6 个工作区，
    /// 关一个窗口就变回 2 个"，那个设置就是个摆设。
    pub fn set_fixed(&mut self, fixed: Option<usize>) {
        match fixed {
            Some(count) => {
                let count = count.clamp(Self::MIN_COUNT, Self::MAX_COUNT);
                self.fixed = Some(count);
                self.count = count;
                if self.active >= self.count {
                    self.active = self.count - 1;
                }
            }
            None => {
                self.fixed = None;
            }
        }
    }

    pub fn fixed(&self) -> Option<usize> {
        self.fixed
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

    /// 保证 `index` 是个合法工作区，返回**实际**可用的索引。
    ///
    /// 动态模式下超出范围就扩容（GNOME 里把窗口拖到"新工作区"就是这种效果）；
    /// 固定模式下不扩容，返回最后一个工作区——否则窗口会被放到一个不存在的工作区，
    /// 从任何地方都看不见它。
    pub fn ensure(&mut self, index: usize) -> usize {
        if let Some(fixed) = self.fixed {
            return index.min(fixed - 1);
        }
        if index >= self.count {
            self.count = index + 1;
        }
        index
    }

    /// 依据"最后一个有窗口的工作区"重整数量。
    ///
    /// - 末尾始终保留一个空工作区
    /// - 回收末尾多余的空工作区
    /// - 当前工作区越界时夹紧
    pub fn normalize(&mut self, last_occupied: Option<usize>) {
        if let Some(fixed) = self.fixed {
            self.count = fixed;
            if self.active >= self.count {
                self.active = self.count - 1;
            }
            return;
        }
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
        assert_eq!(ws.ensure(4), 4);
        assert_eq!(ws.count(), 5);
        assert!(ws.contains(4));
    }

    #[test]
    fn fixed_count_survives_normalize() {
        let mut ws = Workspaces::new();
        ws.set_fixed(Some(6));
        assert_eq!(ws.count(), 6);
        // 关掉所有窗口也不会缩回 2 个（否则"固定 6 个"就是摆设）
        ws.normalize(None);
        assert_eq!(ws.count(), 6);
        ws.normalize(Some(1));
        assert_eq!(ws.count(), 6);
    }

    #[test]
    fn fixed_count_clamps_and_protects_active() {
        let mut ws = Workspaces::new();
        ws.set_fixed(Some(4));
        ws.switch_to(3);
        ws.set_fixed(Some(2));
        assert_eq!(ws.count(), 2);
        assert_eq!(ws.active(), 1, "当前工作区被夹进新范围");

        // 上限/下限
        ws.set_fixed(Some(99));
        assert_eq!(ws.count(), Workspaces::MAX_COUNT);
        ws.set_fixed(Some(0));
        assert_eq!(ws.count(), Workspaces::MIN_COUNT);
    }

    #[test]
    fn fixed_mode_does_not_grow_for_far_moves() {
        let mut ws = Workspaces::new();
        ws.set_fixed(Some(3));
        assert_eq!(ws.ensure(9), 2, "固定模式下夹到最后一个");
        assert_eq!(ws.count(), 3);
    }

    #[test]
    fn switching_back_to_dynamic_restores_growth() {
        let mut ws = Workspaces::new();
        ws.set_fixed(Some(6));
        ws.set_fixed(None);
        ws.normalize(None);
        assert_eq!(ws.count(), 2);
        assert_eq!(ws.ensure(3), 3);
        assert_eq!(ws.count(), 4);
    }
}
