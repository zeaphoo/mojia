//! 左右分屏（Firefox Split View 那种：**只有两栏，不分上下**）。
//!
//! 为什么不做树：上下分屏的价值远低于它带来的复杂度（命中区、嵌套比例、折叠恢复），
//! 而"并存两个页面"这个真需求两栏就满足了。要上下分屏的时候，用户开两个窗口更省事。
//!
//! 不变量（都有测试）：
//!
//! 1. `left != right`（同一个标签不能占两栏）；
//! 2. `ratio` 永远在 `MIN_RATIO..=MAX_RATIO`（拖到边框也不会把某一栏拖没）；
//! 3. 两栏里任意一栏的标签被关掉 → 分屏结束（另一栏回到整页）。

use serde::{Deserialize, Serialize};

pub type TabId = u64;

/// 左栏最小/最大占比：再窄就没法看了
pub const MIN_RATIO: f64 = 0.2;
pub const MAX_RATIO: f64 = 0.8;
pub const DEFAULT_RATIO: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "左",
            Self::Right => "右",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplitView {
    pub left: TabId,
    pub right: TabId,
    #[serde(default = "default_ratio")]
    pub ratio: f64,
    #[serde(default = "default_focus")]
    pub focus: Side,
}

fn default_ratio() -> f64 {
    DEFAULT_RATIO
}

fn default_focus() -> Side {
    Side::Right
}

impl SplitView {
    /// 两个不同标签才能分屏；默认把焦点给右栏（"新开的那一栏"）
    pub fn new(left: TabId, right: TabId) -> Option<Self> {
        if left == right {
            return None;
        }
        Some(Self {
            left,
            right,
            ratio: DEFAULT_RATIO,
            focus: Side::Right,
        })
    }

    pub fn side_of(&self, tab: TabId) -> Option<Side> {
        if tab == self.left {
            Some(Side::Left)
        } else if tab == self.right {
            Some(Side::Right)
        } else {
            None
        }
    }

    pub fn tab(&self, side: Side) -> TabId {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }

    pub fn focused_tab(&self) -> TabId {
        self.tab(self.focus)
    }

    pub fn other(side: Side) -> Side {
        match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    pub fn focus_side(&mut self, side: Side) {
        self.focus = side;
    }

    /// 拖动分隔条：夹在 `MIN_RATIO..=MAX_RATIO`
    pub fn set_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            self.ratio = ratio.clamp(MIN_RATIO, MAX_RATIO);
        }
    }

    /// 把某一栏换成另一个标签；换成"另一栏已有的标签"没有意义 → 返回 false
    pub fn replace(&mut self, side: Side, tab: TabId) -> bool {
        if self.tab(Self::other(side)) == tab {
            return false;
        }
        match side {
            Side::Left => self.left = tab,
            Side::Right => self.right = tab,
        }
        self.focus = side;
        true
    }

    /// 标签被关掉了：如果它正在分屏里，返回 `true` 表示"分屏该结束了"
    pub fn on_tab_closed(&mut self, tab: TabId) -> bool {
        self.side_of(tab).is_some()
    }

    /// 校验（从会话恢复时用）
    pub fn validate(&self) -> Result<(), String> {
        if self.left == self.right {
            return Err("分屏两栏是同一个标签".to_string());
        }
        if !(MIN_RATIO..=MAX_RATIO).contains(&self.ratio) {
            return Err(format!("分屏比例 {} 越界", self.ratio));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_two_different_tabs() {
        assert!(SplitView::new(1, 2).is_some());
        assert!(SplitView::new(1, 1).is_none());
    }

    #[test]
    fn sides_and_focus() {
        let mut split = SplitView::new(1, 2).unwrap();
        assert_eq!(split.side_of(1), Some(Side::Left));
        assert_eq!(split.side_of(2), Some(Side::Right));
        assert_eq!(split.side_of(3), None);
        assert_eq!(split.focused_tab(), 2);
        split.focus_side(Side::Left);
        assert_eq!(split.focused_tab(), 1);
        assert_eq!(SplitView::other(Side::Left), Side::Right);
    }

    #[test]
    fn ratio_is_clamped() {
        let mut split = SplitView::new(1, 2).unwrap();
        split.set_ratio(0.0);
        assert_eq!(split.ratio, MIN_RATIO);
        split.set_ratio(5.0);
        assert_eq!(split.ratio, MAX_RATIO);
        split.set_ratio(f64::NAN);
        assert_eq!(split.ratio, MAX_RATIO, "NaN 不能污染比例");
        split.set_ratio(0.33);
        assert!((split.ratio - 0.33).abs() < 1e-9);
    }

    #[test]
    fn replace_swaps_a_side_and_refuses_duplicates() {
        let mut split = SplitView::new(1, 2).unwrap();
        assert!(!split.replace(Side::Right, 1), "不能把左栏的标签放到右栏");
        assert!(split.replace(Side::Right, 3));
        assert_eq!(split.right, 3);
        assert_eq!(split.focus, Side::Right);
        assert!(split.replace(Side::Left, 4));
        assert_eq!(split.left, 4);
        assert_eq!(split.focus, Side::Left);
    }

    #[test]
    fn closing_a_member_ends_the_split() {
        let mut split = SplitView::new(1, 2).unwrap();
        assert!(!split.on_tab_closed(9));
        assert!(split.on_tab_closed(1));
        assert!(split.on_tab_closed(2));
    }

    #[test]
    fn validate_rejects_bad_state() {
        let mut split = SplitView::new(1, 2).unwrap();
        split.validate().unwrap();
        split.ratio = 0.99;
        assert!(split.validate().is_err());
        let mut split = SplitView::new(1, 2).unwrap();
        split.right = 1;
        assert!(split.validate().is_err());
    }

    #[test]
    fn serde_roundtrip_with_defaults() {
        let split = SplitView::new(1, 2).unwrap();
        let json = serde_json::to_string(&split).unwrap();
        let back: SplitView = serde_json::from_str(&json).unwrap();
        assert_eq!(split, back);
        // 缺字段也能读（老会话）
        let back: SplitView = serde_json::from_str(r#"{"left":1,"right":2}"#).unwrap();
        assert_eq!(back.ratio, DEFAULT_RATIO);
        assert_eq!(back.focus, Side::Right);
    }
}
