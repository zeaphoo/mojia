//! 标注（`Mark`）：画在**成片像素空间**里的矢量图元。
//!
//! ## 为什么标注是矢量而不是"画到像素上"
//!
//! 1. 撤销/删除/改色/改粗细都是改几十字节，不用留整张图的副本；
//! 2. 缩放/旋转时标注跟着走（它活在成片空间里），不会因为放大而变糊；
//! 3. 导出时才按目标分辨率重新光栅化（V4），屏幕与导出用同一份数据。
//!
//! ## 坐标不变量（`docs/24` §6.2 第 2 条）
//!
//! 标注坐标**永远在成片空间**（`Frame::size()` 那个空间）。几何一变（旋转/翻转/裁切），
//! 由 [`Document`](crate::doc::Document) 用 [`Mark::map_final`] 把每个标注点重映射一遍，
//! 这样"先画后裁"与"先裁后画"得到的是同一张图。
//!
//! 尺寸单位一律是**成片像素**（不是屏幕像素）：所以导出和屏幕看到的一致，
//! 屏幕上只是再乘一个视图缩放。

use crate::frame::RectI;

/// 一个点（成片像素，可以是小数——拖动时会有亚像素）。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// 浮点矩形（成片像素）。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// 由两个对角点构造（自动归一化方向）。
    pub fn from_points(a: Point, b: Point) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (b.x - a.x).abs(),
            h: (b.y - a.y).abs(),
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> Point {
        Point::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// 四周各放大 `margin`（描边宽度的一半要算进去，否则"可见像素"会跑出 bbox）。
    pub fn expand(&self, margin: f64) -> Self {
        Self {
            x: self.x - margin,
            y: self.y - margin,
            w: self.w + margin * 2.0,
            h: self.h + margin * 2.0,
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    pub fn intersects(&self, other: &RectF) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn to_rect_i(&self) -> RectI {
        RectI::new(
            self.x.floor() as i32,
            self.y.floor() as i32,
            self.w.ceil() as i32,
            self.h.ceil() as i32,
        )
    }
}

/// 颜色（sRGB + alpha；不预乘，画的时候按 cairo 的要求预乘）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 0..1 的四元组（cairo 用）。
    pub fn unit(self) -> (f64, f64, f64, f64) {
        (
            f64::from(self.r) / 255.0,
            f64::from(self.g) / 255.0,
            f64::from(self.b) / 255.0,
            f64::from(self.a) / 255.0,
        )
    }

    /// 面板上的预设色（红橙黄绿蓝紫白黑）。
    pub const PALETTE: [Color; 8] = [
        Color::rgb(0xe5, 0x39, 0x35),
        Color::rgb(0xf2, 0x8b, 0x2b),
        Color::rgb(0xf7, 0xd0, 0x3d),
        Color::rgb(0x30, 0xc0, 0x5a),
        Color::rgb(0x3b, 0x8e, 0xf5),
        Color::rgb(0x9b, 0x51, 0xe0),
        Color::rgb(0xff, 0xff, 0xff),
        Color::rgb(0x18, 0x18, 0x18),
    ];
}

pub type MarkId = u64;

/// 遮挡样式。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RedactStyle {
    /// 马赛克：`block` 像素一个色块
    Mosaic { block: u32 },
    /// 模糊：`radius` 像素
    Blur { radius: u32 },
}

impl RedactStyle {
    pub const fn label(self) -> &'static str {
        match self {
            RedactStyle::Mosaic { .. } => "马赛克",
            RedactStyle::Blur { .. } => "模糊",
        }
    }

    /// 参数（马赛克是块边长，模糊是半径）。
    pub fn amount(self) -> f64 {
        match self {
            RedactStyle::Mosaic { block } => f64::from(block),
            RedactStyle::Blur { radius } => f64::from(radius),
        }
    }
}

/// 标注类型（面板按它排按钮）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkKind {
    Arrow,
    Line,
    Rect,
    Ellipse,
    Badge,
    Text,
    Pen,
    Highlight,
    Redact,
}

impl MarkKind {
    pub const fn label(self) -> &'static str {
        match self {
            MarkKind::Arrow => "箭头",
            MarkKind::Line => "直线",
            MarkKind::Rect => "矩形",
            MarkKind::Ellipse => "椭圆",
            MarkKind::Badge => "序号",
            MarkKind::Text => "文字",
            MarkKind::Pen => "自由笔",
            MarkKind::Highlight => "荧光笔",
            MarkKind::Redact => "遮挡",
        }
    }

    /// 是不是"安全类"标注（导出时必须按全分辨率重算）。
    pub const fn is_redaction(self) -> bool {
        matches!(self, MarkKind::Redact)
    }
}

/// 图元本体。尺寸单位都是成片像素。
#[derive(Clone, PartialEq, Debug)]
pub enum MarkBody {
    /// 直线/箭头（`arrow` 只影响画不画箭头，几何完全一样）
    Line {
        from: Point,
        to: Point,
        width: f64,
        color: Color,
        arrow: bool,
    },
    /// 矩形/椭圆（`ellipse` 只影响路径怎么构造）
    Box {
        rect: RectF,
        width: f64,
        color: Color,
        ellipse: bool,
        fill: Option<Color>,
    },
    /// 序号徽标（实心圆 + 居中数字）
    Badge {
        at: Point,
        radius: f64,
        text: String,
        bg: Color,
    },
    /// 文字
    Text {
        at: Point,
        text: String,
        size: f64,
        color: Color,
    },
    /// 自由笔（一串点）
    Pen {
        points: Vec<Point>,
        width: f64,
        color: Color,
    },
    /// 荧光笔：同样的折线，但**半透明加粗**（画在图下面一层也行，这里统一叠在上面）
    Highlight {
        points: Vec<Point>,
        width: f64,
        color: Color,
    },
    /// 遮挡：把这块区域的内容毁掉（马赛克/模糊）
    Redact { rect: RectF, style: RedactStyle },
}

/// 带 id 的标注：界面用 id 选中/更新，删除时不会因为下标移动而指错。
#[derive(Clone, PartialEq, Debug)]
pub struct Mark {
    pub id: MarkId,
    pub body: MarkBody,
}

impl Mark {
    /// 新建（id 由 `Document` 分配）。
    pub fn new(body: MarkBody) -> Self {
        Self { id: 0, body }
    }

    pub fn kind(&self) -> MarkKind {
        match &self.body {
            MarkBody::Line { arrow: true, .. } => MarkKind::Arrow,
            MarkBody::Line { .. } => MarkKind::Line,
            MarkBody::Box { ellipse: true, .. } => MarkKind::Ellipse,
            MarkBody::Box { .. } => MarkKind::Rect,
            MarkBody::Badge { .. } => MarkKind::Badge,
            MarkBody::Text { .. } => MarkKind::Text,
            MarkBody::Pen { .. } => MarkKind::Pen,
            MarkBody::Highlight { .. } => MarkKind::Highlight,
            MarkBody::Redact { .. } => MarkKind::Redact,
        }
    }

    /// 包围盒（**含描边宽度的一半**，否则点选/裁剪判定会偏小）。
    ///
    /// 文字用保守估算（`size × 字数 × 0.62`）：精确度量要问字体引擎，
    /// 那是渲染层的事，core 不该依赖字体（见 `docs/24` §20.6 的说明）。
    pub fn bbox(&self) -> RectF {
        match &self.body {
            MarkBody::Line {
                from, to, width, ..
            } => {
                let head = if matches!(self.body, MarkBody::Line { arrow: true, .. }) {
                    width * 4.0
                } else {
                    0.0
                };
                RectF::from_points(*from, *to).expand(width / 2.0 + head * 0.25)
            }
            MarkBody::Box {
                rect, width, fill, ..
            } => {
                let margin = if fill.is_some() { 0.0 } else { width / 2.0 };
                rect.expand(margin)
            }
            MarkBody::Badge {
                at, radius, text, ..
            } => {
                let text_half = text.chars().count().max(1) as f64 * radius * 0.55;
                RectF::new(
                    at.x - radius,
                    at.y - radius,
                    (radius * 2.0).max(text_half * 2.0),
                    radius * 2.0,
                )
            }
            MarkBody::Text { at, text, size, .. } => {
                // 逐字符估宽：ASCII 约 0.55 em，CJK/全角约 1.0 em。
                // 一刀切用 0.62 会让中文标注的 bbox 明显偏小（实测偏小一倍），
                // 于是"点不中文字"、选中框也框不住。
                let width: f64 = text
                    .chars()
                    .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
                    .sum::<f64>()
                    .max(0.6)
                    * size;
                RectF::new(at.x, at.y - size, width, size * 1.35)
            }
            MarkBody::Redact { rect, .. } => *rect,
            MarkBody::Highlight {
                points,
                width,
                color,
            } => {
                // 荧光笔在视觉上更宽，bbox 也跟着放宽一点，免得选中框贴边
                let _ = color;
                polyline_bbox(points, width * 1.5)
            }
            MarkBody::Pen { points, width, .. } => {
                let mut rect = RectF::new(0.0, 0.0, 0.0, 0.0);
                if let Some(first) = points.first() {
                    rect = RectF::new(first.x, first.y, 0.0, 0.0);
                    for p in points {
                        let right = rect.right().max(p.x);
                        let bottom = rect.bottom().max(p.y);
                        rect.x = rect.x.min(p.x);
                        rect.y = rect.y.min(p.y);
                        rect.w = right - rect.x;
                        rect.h = bottom - rect.y;
                    }
                }
                rect.expand(*width / 2.0)
            }
        }
    }

    /// 命中测试：`p` 在命中范围内吗。`tolerance` 一般是"屏幕上 6px 换算成成片像素"。
    pub fn hit_test(&self, p: Point, tolerance: f64) -> bool {
        match &self.body {
            MarkBody::Line {
                from, to, width, ..
            } => distance_to_segment(p, *from, *to) <= width.max(1.0) / 2.0 + tolerance,
            MarkBody::Box {
                rect,
                width,
                fill,
                ellipse,
                ..
            } => {
                if fill.is_some() && !ellipse && rect.contains(p) {
                    return true;
                }
                if *ellipse {
                    // 椭圆：到轮廓的近似距离（归一化半径差 × 平均半径）
                    let center = rect.center();
                    let (rx, ry) = (rect.w / 2.0, rect.h / 2.0);
                    if rx <= 0.0 || ry <= 0.0 {
                        return false;
                    }
                    let dx = (p.x - center.x) / rx;
                    let dy = (p.y - center.y) / ry;
                    let r = (dx * dx + dy * dy).sqrt();
                    let scaled = (r - 1.0).abs() * rx.max(ry);
                    scaled <= width.max(1.0) / 2.0 + tolerance
                } else {
                    let outer = rect.expand(width / 2.0 + tolerance);
                    let inner = rect.expand(-(width / 2.0 + tolerance));
                    outer.contains(p) && !inner.contains(p)
                }
            }
            MarkBody::Badge { at, radius, .. } => {
                let d = ((p.x - at.x).powi(2) + (p.y - at.y).powi(2)).sqrt();
                d <= radius + tolerance
            }
            MarkBody::Text { .. } => self.bbox().expand(tolerance).contains(p),
            MarkBody::Redact { rect, .. } => rect.expand(tolerance).contains(p),
            MarkBody::Highlight { points, width, .. } => {
                let reach = width.max(1.0) / 2.0 + tolerance;
                points
                    .windows(2)
                    .any(|pair| distance_to_segment(p, pair[0], pair[1]) <= reach)
            }
            MarkBody::Pen { points, width, .. } => {
                let reach = width.max(1.0) / 2.0 + tolerance;
                points
                    .windows(2)
                    .any(|pair| distance_to_segment(p, pair[0], pair[1]) <= reach)
                    || (points.len() == 1 && distance(p, points[0]) <= reach)
            }
        }
    }

    /// 平移（拖动标注用）。
    pub fn translate(&mut self, dx: f64, dy: f64) {
        self.map_point(|p| Point::new(p.x + dx, p.y + dy));
    }

    /// 把每个点过一遍变换（几何变化时用）。矩形会重新归一化。
    pub fn map_point(&mut self, f: impl Fn(Point) -> Point) {
        match &mut self.body {
            MarkBody::Line { from, to, .. } => {
                *from = f(*from);
                *to = f(*to);
            }
            MarkBody::Box { rect, .. } => {
                let a = f(Point::new(rect.x, rect.y));
                let b = f(Point::new(rect.right(), rect.bottom()));
                *rect = RectF::from_points(a, b);
            }
            MarkBody::Badge { at, .. } => *at = f(*at),
            MarkBody::Text { at, .. } => *at = f(*at),
            MarkBody::Redact { rect, .. } => {
                let a = f(Point::new(rect.x, rect.y));
                let b = f(Point::new(rect.right(), rect.bottom()));
                *rect = RectF::from_points(a, b);
            }
            MarkBody::Highlight { points, .. } => {
                for p in points.iter_mut() {
                    *p = f(*p);
                }
            }
            MarkBody::Pen { points, .. } => {
                for p in points.iter_mut() {
                    *p = f(*p);
                }
            }
        }
    }

    pub fn color(&self) -> Color {
        match &self.body {
            MarkBody::Line { color, .. }
            | MarkBody::Box { color, .. }
            | MarkBody::Text { color, .. }
            | MarkBody::Pen { color, .. }
            | MarkBody::Highlight { color, .. } => *color,
            MarkBody::Badge { bg, .. } => *bg,
            // 遮挡没有"颜色"，面板改色时给个中性的灰（不影响观感）
            MarkBody::Redact { .. } => Color::rgb(0x80, 0x80, 0x80),
        }
    }

    pub fn set_color(&mut self, next: Color) {
        match &mut self.body {
            MarkBody::Line { color, .. }
            | MarkBody::Box { color, .. }
            | MarkBody::Text { color, .. }
            | MarkBody::Pen { color, .. }
            | MarkBody::Highlight { color, .. } => *color = next,
            MarkBody::Badge { bg, .. } => *bg = next,
            MarkBody::Redact { .. } => {}
        }
    }

    /// 粗细（文字是字号，序号是半径；统一成一个"粗细"手感）。
    pub fn width(&self) -> f64 {
        match &self.body {
            MarkBody::Line { width, .. }
            | MarkBody::Box { width, .. }
            | MarkBody::Pen { width, .. }
            | MarkBody::Highlight { width, .. } => *width,
            MarkBody::Text { size, .. } => *size,
            MarkBody::Badge { radius, .. } => *radius,
            MarkBody::Redact { style, .. } => style.amount(),
        }
    }

    pub fn set_width(&mut self, next: f64) {
        let next = next.clamp(0.5, 512.0);
        match &mut self.body {
            MarkBody::Line { width, .. }
            | MarkBody::Box { width, .. }
            | MarkBody::Pen { width, .. }
            | MarkBody::Highlight { width, .. } => *width = next,
            MarkBody::Text { size, .. } => *size = next,
            MarkBody::Badge { radius, .. } => *radius = next,
            MarkBody::Redact { style, .. } => {
                *style = match *style {
                    RedactStyle::Mosaic { .. } => RedactStyle::Mosaic {
                        block: next.round().clamp(2.0, 128.0) as u32,
                    },
                    RedactStyle::Blur { .. } => RedactStyle::Blur {
                        radius: next.round().clamp(1.0, 64.0) as u32,
                    },
                }
            }
        }
    }

    /// 裁切之后还要不要留（完全在框外就丢掉）。
    pub fn visible_in(&self, area: &RectF) -> bool {
        self.bbox().intersects(area)
    }
}

fn polyline_bbox(points: &[Point], margin: f64) -> RectF {
    let mut rect = RectF::new(0.0, 0.0, 0.0, 0.0);
    if let Some(first) = points.first() {
        rect = RectF::new(first.x, first.y, 0.0, 0.0);
        for p in points {
            let right = rect.right().max(p.x);
            let bottom = rect.bottom().max(p.y);
            rect.x = rect.x.min(p.x);
            rect.y = rect.y.min(p.y);
            rect.w = right - rect.x;
            rect.h = bottom - rect.y;
        }
    }
    rect.expand(margin / 2.0)
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// 点到线段的最短距离（命中测试的核心）。
fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 <= f64::EPSILON {
        return distance(p, a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    distance(p, Point::new(a.x + t * dx, a.y + t * dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color::rgb(0xe5, 0x39, 0x35);

    fn line(from: (f64, f64), to: (f64, f64), width: f64) -> Mark {
        Mark::new(MarkBody::Line {
            from: Point::new(from.0, from.1),
            to: Point::new(to.0, to.1),
            width,
            color: RED,
            arrow: false,
        })
    }

    #[test]
    fn bbox_covers_the_stroke() {
        let mark = line((10.0, 10.0), (110.0, 60.0), 8.0);
        let bbox = mark.bbox();
        // 描边一半 4px 要算进去
        assert!((bbox.x - 6.0).abs() < 1e-9);
        assert!((bbox.y - 6.0).abs() < 1e-9);
        assert!((bbox.right() - 114.0).abs() < 1e-9);
        assert!((bbox.bottom() - 64.0).abs() < 1e-9);
    }

    #[test]
    fn bbox_is_never_empty() {
        // 一个点的自由笔也要有面积，否则点选不到
        let mark = Mark::new(MarkBody::Pen {
            points: vec![Point::new(5.0, 5.0)],
            width: 4.0,
            color: RED,
        });
        let bbox = mark.bbox();
        assert!(bbox.w > 0.0 && bbox.h > 0.0);
    }

    #[test]
    fn hit_test_line_is_width_aware() {
        let mark = line((0.0, 0.0), (100.0, 0.0), 4.0);
        assert!(mark.hit_test(Point::new(50.0, 1.0), 2.0), "线中间附近");
        assert!(mark.hit_test(Point::new(50.0, 4.0), 2.0), "半个线宽 + 容差");
        assert!(!mark.hit_test(Point::new(50.0, 30.0), 2.0), "离得远");
        assert!(mark.hit_test(Point::new(-3.0, 0.0), 4.0), "端点外但容差够");
    }

    #[test]
    fn hit_test_rect_hits_the_border_not_the_hollow_middle() {
        let mark = Mark::new(MarkBody::Box {
            rect: RectF::new(10.0, 10.0, 80.0, 60.0),
            width: 4.0,
            color: RED,
            ellipse: false,
            fill: None,
        });
        assert!(mark.hit_test(Point::new(10.0, 40.0), 2.0), "左边框");
        assert!(!mark.hit_test(Point::new(50.0, 40.0), 2.0), "中间是空的");
        assert!(mark.hit_test(Point::new(50.0, 12.0), 2.0), "上边框");
    }

    #[test]
    fn hit_test_ellipse_and_badge() {
        let ellipse = Mark::new(MarkBody::Box {
            rect: RectF::new(0.0, 0.0, 100.0, 60.0),
            width: 4.0,
            color: RED,
            ellipse: true,
            fill: None,
        });
        // 椭圆最右端点
        assert!(ellipse.hit_test(Point::new(100.0, 30.0), 2.0));
        // 外接矩形的角落不在椭圆上
        assert!(!ellipse.hit_test(Point::new(2.0, 2.0), 2.0));

        let badge = Mark::new(MarkBody::Badge {
            at: Point::new(50.0, 50.0),
            radius: 12.0,
            text: "1".into(),
            bg: RED,
        });
        assert!(badge.hit_test(Point::new(50.0, 50.0), 0.0));
        assert!(badge.hit_test(Point::new(60.0, 50.0), 0.0));
        assert!(!badge.hit_test(Point::new(70.0, 50.0), 0.0));
    }

    #[test]
    fn hit_test_pen_follows_the_polyline() {
        let pen = Mark::new(MarkBody::Pen {
            points: vec![
                Point::new(0.0, 0.0),
                Point::new(50.0, 50.0),
                Point::new(100.0, 0.0),
            ],
            width: 6.0,
            color: RED,
        });
        assert!(pen.hit_test(Point::new(25.0, 25.0), 2.0), "第一段上");
        assert!(pen.hit_test(Point::new(75.0, 25.0), 2.0), "第二段上");
        assert!(!pen.hit_test(Point::new(50.0, 0.0), 2.0), "V 字外面");
    }

    #[test]
    fn translate_moves_everything() {
        let mut mark = line((10.0, 10.0), (20.0, 20.0), 2.0);
        mark.translate(5.0, -3.0);
        assert_eq!(
            mark.body,
            MarkBody::Line {
                from: Point::new(15.0, 7.0),
                to: Point::new(25.0, 17.0),
                width: 2.0,
                color: RED,
                arrow: false,
            }
        );
    }

    /// 旋转/翻转会走 `map_point`：矩形的两个角被映射后要重新归一化。
    #[test]
    fn map_point_normalizes_rects() {
        let mut mark = Mark::new(MarkBody::Box {
            rect: RectF::new(10.0, 20.0, 30.0, 40.0),
            width: 2.0,
            color: RED,
            ellipse: false,
            fill: None,
        });
        // 镜像：x' = 100 - x
        mark.map_point(|p| Point::new(100.0 - p.x, p.y));
        match mark.body {
            MarkBody::Box { rect, .. } => {
                assert!((rect.x - 60.0).abs() < 1e-9, "{rect:?}");
                assert!((rect.w - 30.0).abs() < 1e-9);
            }
            _ => panic!("类型变了"),
        }
    }

    #[test]
    fn color_and_width_are_editable_for_every_kind() {
        let mut marks = [
            line((0.0, 0.0), (10.0, 10.0), 2.0),
            Mark::new(MarkBody::Box {
                rect: RectF::new(0.0, 0.0, 10.0, 10.0),
                width: 2.0,
                color: RED,
                ellipse: true,
                fill: None,
            }),
            Mark::new(MarkBody::Badge {
                at: Point::new(5.0, 5.0),
                radius: 8.0,
                text: "3".into(),
                bg: RED,
            }),
            Mark::new(MarkBody::Text {
                at: Point::new(5.0, 5.0),
                text: "hi".into(),
                size: 16.0,
                color: RED,
            }),
            Mark::new(MarkBody::Pen {
                points: vec![Point::new(0.0, 0.0), Point::new(5.0, 5.0)],
                width: 2.0,
                color: RED,
            }),
        ];
        for mark in marks.iter_mut() {
            mark.set_color(Color::rgb(1, 2, 3));
            assert_eq!(mark.color(), Color::rgb(1, 2, 3));
            mark.set_width(7.0);
            assert!((mark.width() - 7.0).abs() < 1e-9);
            // 宽度有下限/上限，不会变成 0 或无穷
            mark.set_width(0.0);
            assert!(mark.width() >= 0.5);
        }
    }

    /// 文字 bbox 要按 CJK 估宽：一刀切 0.62 em 会让中文标注框住不住。
    #[test]
    fn text_bbox_accounts_for_wide_glyphs() {
        let ascii = Mark::new(MarkBody::Text {
            at: Point::new(0.0, 100.0),
            text: "abc".into(),
            size: 20.0,
            color: RED,
        });
        let cjk = Mark::new(MarkBody::Text {
            at: Point::new(0.0, 100.0),
            text: "标注啊".into(),
            size: 20.0,
            color: RED,
        });
        assert!((ascii.bbox().w - 3.0 * 20.0 * 0.55).abs() < 1e-6);
        assert!((cjk.bbox().w - 3.0 * 20.0).abs() < 1e-6);
        // 命中测试用同一个 bbox：中文末尾也要点得中
        assert!(cjk.hit_test(Point::new(58.0, 90.0), 0.0));
    }

    #[test]
    fn visible_in_drops_marks_outside_the_crop() {
        let inside = line((10.0, 10.0), (20.0, 20.0), 2.0);
        let straddling = line((90.0, 90.0), (110.0, 110.0), 2.0);
        let outside = line((200.0, 200.0), (210.0, 210.0), 2.0);
        let area = RectF::new(0.0, 0.0, 100.0, 100.0);
        assert!(inside.visible_in(&area));
        assert!(straddling.visible_in(&area), "压线要留");
        assert!(!outside.visible_in(&area));
    }
}
