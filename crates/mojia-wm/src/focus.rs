//! 焦点栈（MRU）。
//!
//! 用来实现 `Mod+Tab` / Alt-Tab：最近使用的窗口在最前面，切换时把目标提到最前，
//! 连续按 Tab 就能在两个窗口之间来回跳（和 GNOME 一致）。

use crate::WindowId;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusStack {
    /// MRU 顺序，`order[0]` 是最近聚焦的窗口
    order: Vec<WindowId>,
}

impl FocusStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn contains(&self, id: WindowId) -> bool {
        self.order.contains(&id)
    }

    /// 最近聚焦的窗口
    pub fn most_recent(&self) -> Option<WindowId> {
        self.order.first().copied()
    }

    /// 记录一次聚焦（把窗口提到最前）
    pub fn focus(&mut self, id: WindowId) {
        self.order.retain(|&entry| entry != id);
        self.order.insert(0, id);
    }

    /// 只读快照（MRU 顺序，最近的在前）
    pub fn order_snapshot(&self) -> Vec<WindowId> {
        self.order.clone()
    }

    /// 窗口销毁
    pub fn remove(&mut self, id: WindowId) {
        self.order.retain(|&entry| entry != id);
    }

    /// 从当前焦点往后找一个允许的窗口，并把结果提到最前。
    ///
    /// `allow` 用来过滤掉不可见窗口（例如其它工作区的），保证 `Mod+Tab`
    /// 不会跳到看不见的窗口上。
    pub fn cycle(&mut self, forward: bool, allow: impl Fn(WindowId) -> bool) -> Option<WindowId> {
        if self.order.is_empty() {
            return None;
        }
        let len = self.order.len();

        for step in 1..=len {
            let index = if forward {
                step % len
            } else {
                (len - step % len) % len
            };
            let candidate = self.order[index];
            if allow(candidate) {
                // 提到最前
                self.order.remove(index);
                self.order.insert(0, candidate);
                return Some(candidate);
            }
        }

        None
    }

    /// 跳到最近一个满足条件的窗口（不移动栈顶以外的东西）
    pub fn most_recent_where(&self, allow: impl Fn(WindowId) -> bool) -> Option<WindowId> {
        self.order.iter().copied().find(|&id| allow(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: WindowId) -> bool {
        true
    }

    #[test]
    fn focus_moves_to_front() {
        let mut stack = FocusStack::new();
        stack.focus(1);
        stack.focus(2);
        stack.focus(3);
        assert_eq!(stack.most_recent(), Some(3));

        stack.focus(1);
        assert_eq!(stack.most_recent(), Some(1));
        assert_eq!(stack.len(), 3, "重复聚焦不应产生重复项");
    }

    #[test]
    fn remove_cleans_up() {
        let mut stack = FocusStack::new();
        stack.focus(1);
        stack.focus(2);
        stack.remove(2);
        assert_eq!(stack.most_recent(), Some(1));
        assert!(!stack.contains(2));
    }

    #[test]
    fn cycle_toggles_between_two_windows() {
        let mut stack = FocusStack::new();
        stack.focus(1);
        stack.focus(2);

        // 当前是 2，Tab 一次到 1
        assert_eq!(stack.cycle(true, all), Some(1));
        // 再 Tab 一次回到 2
        assert_eq!(stack.cycle(true, all), Some(2));
    }

    #[test]
    fn cycle_skips_disallowed_windows() {
        let mut stack = FocusStack::new();
        stack.focus(1); // 最旧
        stack.focus(2);
        stack.focus(3); // 当前

        // 只允许 1 和 3（2 在别的工作区）
        let allow = |id: WindowId| id != 2;
        assert_eq!(stack.cycle(true, allow), Some(1));
        // 现在栈序为 [1, 3, 2]；再 Tab 应回到 3
        assert_eq!(stack.cycle(true, allow), Some(3));
    }

    #[test]
    fn cycle_backwards_goes_the_other_way() {
        let mut stack = FocusStack::new();
        stack.focus(1);
        stack.focus(2);
        stack.focus(3);
        // [3,2,1] 反向 → 1
        assert_eq!(stack.cycle(false, all), Some(1));
    }

    #[test]
    fn empty_stack_is_harmless() {
        let mut stack = FocusStack::new();
        assert_eq!(stack.cycle(true, all), None);
        assert_eq!(stack.most_recent_where(all), None);
    }
}
