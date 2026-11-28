//! 边缘吸附：把"光标在输出边缘"翻译成"窗口应该占哪块区域"。
//!
//! 这是 GNOME 式 Stacking 桌面里唯一像 tiling 的部分：
//! 拖到屏幕左边 → 左半屏；拖到左上角 → 左上四分之一；拖到顶部中间 → 最大化。

use mojia_core::{Point, Rect, Size};

/// 判定"贴着边缘"的阈值（逻辑像素）
pub const EDGE_THRESHOLD: i32 = 8;
/// 判定"贴着角落"的水平范围（逻辑像素）
pub const CORNER_WIDTH: i32 = 140;

/// 吸附区域。`Maximized` 只是"占满输出"的一个特例，用同一套机制处理。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum SnapZone {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximized,
}

impl SnapZone {
    /// 该区域在给定输出上的几何。半屏用 `w - w/2` 保证左右两半严格拼满、不重叠。
    pub fn rect(self, output: Rect) -> Rect {
        let half_w = output.w / 2;
        let half_h = output.h / 2;
        let rest_w = output.w - half_w;
        let rest_h = output.h - half_h;

        match self {
            SnapZone::Maximized => output,
            SnapZone::LeftHalf => Rect::new(output.x, output.y, half_w, output.h),
            SnapZone::RightHalf => Rect::new(output.x + half_w, output.y, rest_w, output.h),
            SnapZone::TopHalf => Rect::new(output.x, output.y, output.w, half_h),
            SnapZone::BottomHalf => Rect::new(output.x, output.y + half_h, output.w, rest_h),
            SnapZone::TopLeft => Rect::new(output.x, output.y, half_w, half_h),
            SnapZone::TopRight => Rect::new(output.x + half_w, output.y, rest_w, half_h),
            SnapZone::BottomLeft => Rect::new(output.x, output.y + half_h, half_w, rest_h),
            SnapZone::BottomRight => Rect::new(output.x + half_w, output.y + half_h, rest_w, rest_h),
        }
    }

    pub fn is_quarter(self) -> bool {
        matches!(
            self,
            SnapZone::TopLeft
                | SnapZone::TopRight
                | SnapZone::BottomLeft
                | SnapZone::BottomRight
        )
    }
}

/// 由光标位置判断吸附区域。
///
/// 判定顺序：先看是否贴顶/贴底（可能是角落或最大化），再看左右边缘。
pub fn detect_zone(cursor: Point, output: Rect) -> Option<SnapZone> {
    let near_top = cursor.y <= output.y + EDGE_THRESHOLD;
    let near_bottom = cursor.y >= output.bottom() - EDGE_THRESHOLD;
    let near_left_edge = cursor.x <= output.x + EDGE_THRESHOLD;
    let near_right_edge = cursor.x >= output.right() - EDGE_THRESHOLD;
    let in_left_corner = cursor.x <= output.x + CORNER_WIDTH;
    let in_right_corner = cursor.x >= output.right() - CORNER_WIDTH;

    if near_top {
        if in_left_corner {
            return Some(SnapZone::TopLeft);
        }
        if in_right_corner {
            return Some(SnapZone::TopRight);
        }
        return Some(SnapZone::Maximized);
    }

    if near_bottom {
        if in_left_corner {
            return Some(SnapZone::BottomLeft);
        }
        if in_right_corner {
            return Some(SnapZone::BottomRight);
        }
        return Some(SnapZone::BottomHalf);
    }

    if near_left_edge {
        return Some(SnapZone::LeftHalf);
    }
    if near_right_edge {
        return Some(SnapZone::RightHalf);
    }

    None
}

/// 拖动一个已吸附的窗口时，把几何"脱开"。
///
/// 保持光标在窗口内的**相对位置**不变（GNOME 就是这么做的）：否则窗口会突然
/// 跳到光标正下方，手感很差。
pub fn detach_rect(current: Rect, restore: Rect, cursor: Point) -> Rect {
    let fx = if current.w > 0 {
        (cursor.x - current.x) as f64 / current.w as f64
    } else {
        0.5
    };
    let fy = if current.h > 0 {
        (cursor.y - current.y) as f64 / current.h as f64
    } else {
        0.5
    };
    // 夹紧一点，避免光标落在窗口边缘时窗口整个跑到光标外侧
    let fx = fx.clamp(0.12, 0.88);
    let fy = fy.clamp(0.06, 0.94);

    Rect::new(
        cursor.x - (restore.w as f64 * fx) as i32,
        cursor.y - (restore.h as f64 * fy) as i32,
        restore.w,
        restore.h,
    )
}

/// 半屏/四分之一区域的中心（用于把光标"送"到区域中心，见 Workspaces 测试）
pub fn zone_center(zone: SnapZone, output: Rect) -> Point {
    zone.rect(output).center()
}

/// 便捷：把输出按给定区域切出的尺寸（用于限制窗口最小/最大）
pub fn zone_size(zone: SnapZone, output: Rect) -> Size {
    zone.rect(output).size()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn halves_tile_exactly() {
        let left = SnapZone::LeftHalf.rect(OUTPUT);
        let right = SnapZone::RightHalf.rect(OUTPUT);
        assert_eq!(left.w + right.w, OUTPUT.w, "左右两半必须拼满");
        assert_eq!(left.right(), right.x, "不能重叠也不能留缝");
        assert_eq!(left.h, OUTPUT.h);
    }

    #[test]
    fn quarters_tile_exactly_with_odd_size() {
        // 奇数尺寸最容易暴露 "除不尽" 的缝隙
        let output = Rect::new(0, 0, 1921, 1081);
        for (a, b) in [
            (SnapZone::TopLeft, SnapZone::TopRight),
            (SnapZone::BottomLeft, SnapZone::BottomRight),
        ] {
            assert_eq!(a.rect(output).w + b.rect(output).w, output.w);
            assert_eq!(a.rect(output).right(), b.rect(output).x);
        }
        let tl = SnapZone::TopLeft.rect(output);
        let bl = SnapZone::BottomLeft.rect(output);
        assert_eq!(tl.h + bl.h, output.h);
        assert_eq!(tl.bottom(), bl.y);
    }

    #[test]
    fn dot_rect_keeps_output_unmodified() {
        // 非零原点的输出（多显示器）也不能加偏移错误
        let output = Rect::new(1920, 0, 1280, 720);
        let left = SnapZone::LeftHalf.rect(output);
        assert_eq!(left.x, 1920);
        assert_eq!(left.w, 640);
        assert_eq!(SnapZone::Maximized.rect(output), output);
    }

    #[test]
    fn detect_left_and_right_halves() {
        assert_eq!(detect_zone(Point::new(2, 500), OUTPUT), Some(SnapZone::LeftHalf));
        assert_eq!(
            detect_zone(Point::new(1918, 500), OUTPUT),
            Some(SnapZone::RightHalf)
        );
        assert_eq!(detect_zone(Point::new(960, 500), OUTPUT), None);
    }

    #[test]
    fn detect_corners_and_maximize() {
        assert_eq!(detect_zone(Point::new(3, 3), OUTPUT), Some(SnapZone::TopLeft));
        assert_eq!(
            detect_zone(Point::new(1917, 2), OUTPUT),
            Some(SnapZone::TopRight)
        );
        assert_eq!(
            detect_zone(Point::new(4, 1078), OUTPUT),
            Some(SnapZone::BottomLeft)
        );
        // 顶部中间 = 最大化
        assert_eq!(detect_zone(Point::new(960, 1), OUTPUT), Some(SnapZone::Maximized));
    }

    #[test]
    fn detach_keeps_relative_pointer_position() {
        let snapped = Rect::new(0, 0, 960, 1080);
        let restore = Rect::new(400, 300, 800, 600);
        // 光标在半屏的右下角附近
        let cursor = Point::new(900, 1000);
        let detached = detach_rect(snapped, restore, cursor);

        let fx = (cursor.x - detached.x) as f64 / detached.w as f64;
        let fy = (cursor.y - detached.y) as f64 / detached.h as f64;
        // 原始比例 fx=900/960≈0.9375 被夹到 0.88；fy=1000/1080≈0.926 在范围内不动
        assert!((fx - 0.88).abs() < 0.01, "fx={fx}");
        assert!((fy - 0.926).abs() < 0.01, "fy={fy}");
        assert_eq!(detached.size(), restore.size());
    }
}
