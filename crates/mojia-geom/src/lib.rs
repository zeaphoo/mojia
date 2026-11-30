//! 几何类型。
//!
//! 刻意不依赖 Smithay：合成器里的逻辑坐标是 i32 逻辑像素，
//! 而这里只做纯计算——可以脱离 Wayland、脱离 GL 做单元测试。

use std::{fmt, ops};

/// 逻辑坐标点
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const ZERO: Point = Point { x: 0, y: 0 };

    pub const fn new(x: i32, y: i32) -> Self {
        Point { x, y }
    }

    pub fn distance_to(self, other: Point) -> f64 {
        let dx = (other.x - self.x) as f64;
        let dy = (other.y - self.y) as f64;
        (dx * dx + dy * dy).sqrt()
    }
}

impl From<(i32, i32)> for Point {
    fn from((x, y): (i32, i32)) -> Self {
        Point { x, y }
    }
}

impl ops::Add for Point {
    type Output = Point;
    fn add(self, rhs: Point) -> Point {
        Point::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl ops::Sub for Point {
    type Output = Point;
    fn sub(self, rhs: Point) -> Point {
        Point::new(self.x - rhs.x, self.y - rhs.y)
    }
}

/// 逻辑尺寸
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

impl Size {
    pub const fn new(w: i32, h: i32) -> Self {
        Size { w, h }
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

impl From<(i32, i32)> for Size {
    fn from((w, h): (i32, i32)) -> Self {
        Size { w, h }
    }
}

/// 逻辑矩形（左上角 + 尺寸）
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn from_size(size: Size) -> Self {
        Rect::new(0, 0, size.w, size.h)
    }

    pub fn loc(self) -> Point {
        Point::new(self.x, self.y)
    }

    pub fn size(self) -> Size {
        Size::new(self.w, self.h)
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.w / 2, self.y + self.h / 2)
    }

    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x
            && point.y >= self.y
            && point.x < self.right()
            && point.y < self.bottom()
    }

    pub fn with_loc(self, loc: Point) -> Rect {
        Rect { x: loc.x, y: loc.y, ..self }
    }

    pub fn with_size(self, size: Size) -> Rect {
        Rect { w: size.w, h: size.h, ..self }
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// 缩放到一半（用于工作区缩略图等）
    pub fn scaled(self, factor: f64) -> Rect {
        Rect::new(
            (self.x as f64 * factor) as i32,
            (self.y as f64 * factor) as i32,
            (self.w as f64 * factor) as i32,
            (self.h as f64 * factor) as i32,
        )
    }

    /// 把矩形限制在 `bounds` 内（保证尺寸不超界、位置可见）
    pub fn clamp_within(self, bounds: Rect) -> Rect {
        let w = self.w.min(bounds.w).max(1);
        let h = self.h.min(bounds.h).max(1);
        let x = self.x.clamp(bounds.x, bounds.right() - w);
        let y = self.y.clamp(bounds.y, bounds.bottom() - h);
        Rect::new(x, y, w, h)
    }
}

impl fmt::Display for Rect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}+{}+{}", self.w, self.h, self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_basics() {
        let r = Rect::new(10, 20, 100, 50);
        assert_eq!(r.right(), 110);
        assert_eq!(r.bottom(), 70);
        assert_eq!(r.center(), Point::new(60, 45));
        assert!(r.contains(Point::new(10, 20)));
        assert!(r.contains(Point::new(109, 69)));
        assert!(!r.contains(Point::new(110, 70)));
    }

    #[test]
    fn clamp_keeps_window_inside() {
        let bounds = Rect::new(0, 0, 1920, 1080);
        let r = Rect::new(1800, 1000, 400, 300).clamp_within(bounds);
        assert_eq!(r.w, 400);
        assert_eq!(r.right(), 1920);
        assert_eq!(r.bottom(), 1080);
    }

    #[test]
    fn clamp_shrinks_oversized() {
        let bounds = Rect::new(0, 0, 800, 600);
        let r = Rect::new(-50, -50, 1000, 900).clamp_within(bounds);
        assert_eq!(r, Rect::new(0, 0, 800, 600));
    }
}
