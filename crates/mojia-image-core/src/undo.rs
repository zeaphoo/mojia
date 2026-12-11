//! 撤销栈：**快照式**（存"变更前的状态"，变更后新状态由调用方传入）。
//!
//! 为什么快照式而不是"反向操作"：`Frame` 只有两个字段（`d4` + `crop`，约 40 字节），
//! 快照比写反向操作**更简单也更不容易错** —— 反向操作最容易在"裁切和旋转交错"时写错，
//! 而那正是我们最在意的场景（`docs/24` §6.1）。
//!
//! 代价要说清楚：这套只适合"状态小"的编辑。等 V3 加了标注（`Vec<Mark>` 可能上千项），
//! 就要换成"按变更粒度记录"（新增/删除/改属性），否则每步都克隆整个列表。
//! 到那时 `Document` 里的 `UndoStack<Frame>` 会分成两个栈（几何快照 + 标注增量）。

/// 有上限的撤销栈。
pub struct UndoStack<T> {
    limit: usize,
    undo: Vec<T>,
    redo: Vec<T>,
}

impl<T> UndoStack<T> {
    /// 默认上限 200 步（`docs/24` §6.3）。
    pub fn new() -> Self {
        Self::with_limit(200)
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// 记录"变更前"的状态。任何新编辑都会让 redo 失效（与所有编辑器一致）。
    pub fn record(&mut self, previous: T) {
        self.undo.push(previous);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// 撤销：把 `current` 放进 redo，返回要恢复的状态。
    pub fn undo(&mut self, current: T) -> Option<T> {
        let previous = self.undo.pop()?;
        self.redo.push(current);
        Some(previous)
    }

    /// 重做：把 `current` 放回 undo，返回要恢复的状态。
    pub fn redo(&mut self, current: T) -> Option<T> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// (可撤销步数, 可重做步数)
    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

impl<T> Default for UndoStack<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_walks_the_history() {
        let mut stack: UndoStack<i32> = UndoStack::new();
        stack.record(1);
        stack.record(2);
        assert_eq!(stack.depth(), (2, 0));
        assert_eq!(stack.undo(3), Some(2));
        assert_eq!(stack.undo(2), Some(1));
        assert_eq!(stack.undo(1), None, "栈空了要返回 None");
        assert_eq!(stack.depth(), (0, 2));
        assert_eq!(stack.redo(1), Some(2));
        assert_eq!(stack.redo(2), Some(3));
        assert!(!stack.can_redo());
    }

    #[test]
    fn new_edit_drops_the_redo_branch() {
        let mut stack: UndoStack<i32> = UndoStack::new();
        stack.record(1);
        stack.undo(2);
        assert!(stack.can_redo());
        stack.record(7);
        assert!(!stack.can_redo(), "新的编辑必须让 redo 失效");
    }

    #[test]
    fn limit_drops_the_oldest() {
        let mut stack: UndoStack<i32> = UndoStack::with_limit(3);
        for value in 0..5 {
            stack.record(value);
        }
        assert_eq!(stack.depth(), (3, 0));
        assert_eq!(stack.undo(99), Some(4), "留下的是最近的 3 步");
        assert_eq!(stack.undo(4), Some(3));
        assert_eq!(stack.undo(3), Some(2));
        assert_eq!(stack.undo(2), None);
    }

    #[test]
    fn clear_drops_everything() {
        let mut stack: UndoStack<i32> = UndoStack::new();
        stack.record(1);
        stack.undo(2);
        stack.clear();
        assert_eq!(stack.depth(), (0, 0));
    }
}
