//! 逻辑坐标类型与 smithay 类型之间的转换。
//!
//! `mojia-geom` 刻意不依赖 smithay，所以边界上做一层薄转换。

use mojia_geom::{Point as MjPoint, Rect as MjRect, Size as MjSize};
use smithay::utils::{Logical, Point, Rectangle, Size};

pub fn point_to_mj(p: Point<i32, Logical>) -> MjPoint {
    MjPoint::new(p.x, p.y)
}

pub fn point_from_mj(p: MjPoint) -> Point<i32, Logical> {
    (p.x, p.y).into()
}

pub fn rect_to_mj(r: Rectangle<i32, Logical>) -> MjRect {
    MjRect::new(r.loc.x, r.loc.y, r.size.w, r.size.h)
}

pub fn rect_from_mj(r: MjRect) -> Rectangle<i32, Logical> {
    Rectangle::new((r.x, r.y).into(), (r.w, r.h).into())
}

pub fn size_from_mj(s: MjSize) -> Size<i32, Logical> {
    (s.w, s.h).into()
}

pub fn size_to_mj(s: Size<i32, Logical>) -> MjSize {
    MjSize::new(s.w, s.h)
}
