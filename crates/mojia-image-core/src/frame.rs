//! `Frame`：一张图的**几何状态**（朝向 + 裁切），以及把像素落成成片的方法。
//!
//! ## 为什么几何只有两个字段
//!
//! 旋转 90°·n 与翻转合起来是 D4（8 个元素，见 [`crate::geom`]），裁切是把已定向空间里
//! 的一个矩形抠出来。于是"这张图现在长什么样"= `(d4, crop)` 两个字段，约 40 字节：
//!
//! - **撤销只需存快照**（不需要存像素，也不需要回放 op 列表）；
//! - **"旋转→裁切→再旋转"不会切错地方** —— 每做一次旋转，裁切矩形跟着重映射
//!   （[`remap_rect`]），永远记在"当前已定向空间"里；
//! - 显示时把它当仿射变换用（cairo 直接画），**不重算像素**；导出时用
//!   [`Frame::materialize`] 落一次像素（V4）。
//!
//! 坐标系三层（写下来免得每次重新推）：
//!
//! ```text
//! base（decode 出来的像素，EXIF 已烧进去）
//!   ── d4 ──►  oriented（已定向）
//!                ── crop ──►  final（成片 = 用户看到的 = 导出的）
//! ```

use crate::geom::D4;
use crate::raster::{Raster, RasterError};

/// 整数矩形（像素，左上原点，右/下开区间）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// 整块 `size`（原点在左上）。
    pub const fn full(size: (u32, u32)) -> Self {
        Self {
            x: 0,
            y: 0,
            w: size.0 as i32,
            h: size.1 as i32,
        }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// 尺寸（负数按 0 算；`i32::max` 还不是 const，所以写成三元）。
    pub const fn size(&self) -> (u32, u32) {
        (
            if self.w > 0 { self.w as u32 } else { 0 },
            if self.h > 0 { self.h as u32 } else { 0 },
        )
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// 夹在这个尺寸之内（坐标为负或越界时收回图内）。
    pub fn clamp_to(&self, size: (u32, u32)) -> Self {
        let (limit_w, limit_h) = (size.0 as i32, size.1 as i32);
        let x = self.x.clamp(0, limit_w);
        let y = self.y.clamp(0, limit_h);
        let w = self.w.max(0).min(limit_w - x);
        let h = self.h.max(0).min(limit_h - y);
        Self { x, y, w, h }
    }

    /// 平移 `(dx, dy)`（裁切框拖动用它）。
    pub const fn offset(&self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: self.w,
            h: self.h,
        }
    }
}

/// 几何状态：朝向 + 裁切。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Frame {
    /// base → oriented
    pub d4: D4,
    /// oriented 空间里的裁切；`None` = 整张
    pub crop: Option<RectI>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("裁切区域为空（{0}×{1}）")]
    EmptyCrop(i32, i32),
    #[error("裁切区域超出图像（{rect:?} 不在 {size:?} 内）")]
    CropOutOfBounds { rect: RectI, size: (u32, u32) },
}

impl Frame {
    pub const IDENTITY: Frame = Frame {
        d4: D4::IDENTITY,
        crop: None,
    };

    /// 已定向空间的尺寸。
    pub fn oriented(&self, base: (u32, u32)) -> (u32, u32) {
        self.d4.size_of(base.0, base.1)
    }

    /// 裁切矩形（`None` 就是整张已定向空间）。
    pub fn crop_in(&self, base: (u32, u32)) -> RectI {
        self.crop
            .unwrap_or_else(|| RectI::full(self.oriented(base)))
    }

    /// 成片尺寸（**永远等于 `crop_in().size()`**，这是一条不变量）。
    pub fn size(&self, base: (u32, u32)) -> (u32, u32) {
        self.crop_in(base).size()
    }

    pub fn is_identity(&self) -> bool {
        self.d4 == D4::IDENTITY && self.crop.is_none()
    }

    /// 在当前朝向/裁切之上再做一个 D4 变换（旋转/翻转）。
    ///
    /// 裁切矩形要跟着重映射：否则"先裁再转"会切到别的区域（这是同类软件最经典的一类 bug）。
    pub fn then(self, extra: D4, base: (u32, u32)) -> Frame {
        let oriented = self.oriented(base);
        let crop = self.crop.map(|rect| remap_rect(rect, oriented, extra));
        Frame {
            d4: self.d4.then(extra),
            crop,
        }
    }

    /// 裁切：`selection` 是**成片坐标**里的矩形（用户拖出来的框）。
    pub fn cropped(self, selection: RectI, base: (u32, u32)) -> Result<Frame, FrameError> {
        let current = self.crop_in(base);
        let selection = selection.clamp_to(current.size());
        if selection.is_empty() {
            return Err(FrameError::EmptyCrop(selection.w, selection.h));
        }
        let oriented = self.oriented(base);
        let rect = RectI::new(
            current.x + selection.x,
            current.y + selection.y,
            selection.w,
            selection.h,
        );
        if rect.x < 0
            || rect.y < 0
            || rect.right() > oriented.0 as i32
            || rect.bottom() > oriented.1 as i32
        {
            return Err(FrameError::CropOutOfBounds {
                rect,
                size: oriented,
            });
        }
        Ok(Frame {
            d4: self.d4,
            crop: Some(rect),
        })
    }

    /// 把 base 像素落成成片像素（**导出/V4 与"对照测试"用**；屏幕绘制走 cairo 变换）。
    pub fn materialize(&self, base: &Raster) -> Result<Raster, RasterError> {
        let size = (base.width, base.height);
        let oriented = base.clone().oriented(self.d4);
        let crop = self.crop_in(size);
        if crop.x == 0 && crop.y == 0 && crop.size() == (oriented.width, oriented.height) {
            return Ok(oriented);
        }
        oriented.cropped(crop)
    }
}

/// 把一个矩形从"变换前的空间"重映射到"`d` 之后的空间"。
///
/// 做法：把矩形四角按**边**坐标映射（`[x, x+w] × [y, y+h]` → 单位坐标 → `d.map_unit`
/// → 新空间），再取包围盒。D4 全是轴对齐变换，所以包围盒是精确的。
pub fn remap_rect(rect: RectI, space: (u32, u32), d: D4) -> RectI {
    let (w, h) = (f64::from(space.0.max(1)), f64::from(space.1.max(1)));
    // `map_unit` 给的是**新空间**的归一化坐标，所以要按新尺寸还原
    let (new_w, new_h) = d.size_of(space.0, space.1);
    let (nw, nh) = (f64::from(new_w.max(1)), f64::from(new_h.max(1)));
    let corners = [
        (f64::from(rect.x), f64::from(rect.y)),
        (f64::from(rect.right()), f64::from(rect.y)),
        (f64::from(rect.x), f64::from(rect.bottom())),
        (f64::from(rect.right()), f64::from(rect.bottom())),
    ];
    let (mut min_x, mut min_y) = (f64::MAX, f64::MAX);
    let (mut max_x, mut max_y) = (f64::MIN, f64::MIN);
    for (x, y) in corners {
        let (u, v) = d.map_unit((x / w, y / h));
        // 落回**新空间**的像素坐标
        let (u, v) = (u * nw, v * nh);
        min_x = min_x.min(u);
        min_y = min_y.min(v);
        max_x = max_x.max(u);
        max_y = max_y.max(v);
    }
    let x = min_x.round() as i32;
    let y = min_y.round() as i32;
    let right = max_x.round() as i32;
    let bottom = max_y.round() as i32;
    RectI::new(
        x.clamp(0, new_w as i32),
        y.clamp(0, new_h as i32),
        (right - x).clamp(0, new_w as i32 - x.max(0)),
        (bottom - y).clamp(0, new_h as i32 - y.max(0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster(w: u32, h: u32) -> Raster {
        // 每个像素的 R 通道 = 序号，便于断言"哪个像素跑到哪去了"
        let mut pixels = Vec::new();
        for index in 0..(w * h) as u8 {
            pixels.extend_from_slice(&[index, 0, 0, 0xff]);
        }
        Raster::new(w, h, pixels).expect("构造")
    }

    /// 不变量①：成片尺寸恒等于裁切尺寸（或整张已定向尺寸）。
    #[test]
    fn size_is_always_the_crop_size() {
        let base = (7u32, 5u32);
        let mut frame = Frame::IDENTITY;
        assert_eq!(frame.size(base), (7, 5));
        for d in D4::ALL {
            let f = frame.then(d, base);
            assert_eq!(f.size(base), f.crop_in(base).size(), "{d:?}");
            // 旋转奇数次则宽高互换
            assert_eq!(f.size(base), d.size_of(7, 5), "{d:?}");
        }
        frame = frame.cropped(RectI::new(1, 1, 3, 2), base).expect("裁切");
        assert_eq!(frame.size(base), (3, 2));
        for d in D4::ALL {
            let f = frame.then(d, base);
            assert_eq!(f.size(base), f.crop_in(base).size(), "{d:?}");
        }
    }

    /// 裁切记的是**成片坐标**：先裁一次再裁一次，是"在已裁的图上再裁"。
    #[test]
    fn crops_compose() {
        let base = (10u32, 10u32);
        let first = Frame::IDENTITY
            .cropped(RectI::new(2, 3, 6, 5), base)
            .expect("第一次");
        assert_eq!(first.crop, Some(RectI::new(2, 3, 6, 5)));
        let second = first.cropped(RectI::new(1, 1, 2, 2), base).expect("第二次");
        assert_eq!(second.crop, Some(RectI::new(3, 4, 2, 2)));
        assert_eq!(second.size(base), (2, 2));
    }

    #[test]
    fn empty_and_out_of_bounds_crops_are_rejected() {
        let base = (10u32, 8u32);
        assert!(matches!(
            Frame::IDENTITY.cropped(RectI::new(2, 2, 0, 3), base),
            Err(FrameError::EmptyCrop(..))
        ));
        // 越界会被夹回图内（不是报错）——用户把框拖到图外是常见操作
        let f = Frame::IDENTITY
            .cropped(RectI::new(-5, -5, 100, 100), base)
            .expect("夹回");
        assert_eq!(f.crop, Some(RectI::new(0, 0, 10, 8)));
    }

    /// `remap_rect` 与"逐像素照做"必须一致：这是"旋转→裁切→再旋转"不切错的前提。
    #[test]
    fn remap_rect_matches_pixel_level_math() {
        let space = (6u32, 4u32);
        let rect = RectI::new(1, 1, 3, 2);
        // 顺时针 90°：x' = H - (y+h)、y' = x、宽高互换
        assert_eq!(
            remap_rect(rect, space, D4::new(1, false)),
            RectI::new(4 - (1 + 2), 1, 2, 3)
        );
        // 水平翻转：x' = W - (x+w)
        assert_eq!(
            remap_rect(rect, space, D4::new(0, true)),
            RectI::new(6 - (1 + 3), 1, 3, 2)
        );
        // 180°：两边都翻
        assert_eq!(
            remap_rect(rect, space, D4::new(2, false)),
            RectI::new(6 - 4, 4 - 3, 3, 2)
        );
        // 单位元：不动
        assert_eq!(remap_rect(rect, space, D4::IDENTITY), rect);
        // 整张图旋转之后还是整张（宽高互换）
        assert_eq!(
            remap_rect(RectI::full(space), space, D4::new(1, false)),
            RectI::full((4, 6))
        );
    }

    /// "旋转 → 裁切 → 再旋转"与**逐像素**做的结果必须逐像素一致。
    ///
    /// 这就是 §6.1 说的那个经典 bug 的回归测试：顺序回放的实现在这里会切错地方。
    #[test]
    fn rotate_crop_rotate_matches_an_oracle() {
        let base = raster(6, 4);
        let base_size = (6, 4);
        let cw = D4::new(1, false);

        // 我们的路径：Frame 记账
        let frame = Frame::IDENTITY
            .then(cw, base_size)
            .cropped(RectI::new(1, 1, 3, 3), base_size)
            .expect("裁切")
            .then(cw, base_size);
        let ours = frame.materialize(&base).expect("落像素");

        // 参照实现：老老实实一步步搬像素
        let mut oracle = base.clone().oriented(cw); // 6×4 → 4×6
        oracle = oracle.cropped(RectI::new(1, 1, 3, 3)).expect("裁切"); // 3×3
        let oracle = oracle.oriented(cw); // 3×3

        assert_eq!((ours.width, ours.height), (oracle.width, oracle.height));
        assert_eq!(
            ours.pixels, oracle.pixels,
            "旋转→裁切→旋转 与逐像素结果不一致"
        );
    }

    /// 翻转与旋转的相互作用：先左右翻转再转 90° ≠ 先转 90° 再左右翻转，
    /// 但两条路径都必须与"逐像素"一致（顺序不能靠猜）。
    #[test]
    fn flip_and_rotate_compose_like_pixels() {
        let base = raster(5, 3);
        let size = (5, 3);
        let flip = D4::new(0, true);
        let cw = D4::new(1, false);
        for (name, frame) in [
            ("翻转后转", Frame::IDENTITY.then(flip, size).then(cw, size)),
            ("转后翻转", Frame::IDENTITY.then(cw, size).then(flip, size)),
            ("逆时针", Frame::IDENTITY.then(D4::new(3, false), size)),
            ("转置", Frame::IDENTITY.then(D4::from_exif(5), size)),
        ] {
            // 参照：从 base 起把 d4 依次施加到像素上
            let expected = {
                let mut r = base.clone();
                for d in frame_steps(name) {
                    r = r.oriented(d);
                }
                r
            };
            let ours = frame.materialize(&base).expect("落像素");
            assert_eq!(
                (ours.width, ours.height),
                (expected.width, expected.height),
                "{name} 尺寸"
            );
            assert_eq!(ours.pixels, expected.pixels, "{name} 像素");
        }
    }

    fn frame_steps(name: &str) -> Vec<D4> {
        let flip = D4::new(0, true);
        let cw = D4::new(1, false);
        match name {
            "翻转后转" => vec![flip, cw],
            "转后翻转" => vec![cw, flip],
            "逆时针" => vec![D4::new(3, false)],
            "转置" => vec![D4::from_exif(5)],
            _ => vec![],
        }
    }

    #[test]
    fn identity_frame_materializes_to_the_same_pixels() {
        let base = raster(4, 3);
        let out = Frame::IDENTITY.materialize(&base).expect("落像素");
        assert_eq!((out.width, out.height), (4, 3));
        assert_eq!(out.pixels, base.pixels);
        assert!(Frame::IDENTITY.is_identity());
    }
}
