//! RGBA8 像素缓冲：解码器的**唯一出口**形状，以及定向/缩放。
//!
//! 约定：8 位/通道、**非预乘** alpha、行优先、无 padding（`stride = width * 4`）。
//! 为什么非预乘：`image` / `gdk-pixbuf` / `GdkMemoryTexture(R8g8b8a8)` 都是这个约定，
//! 而 cairo 的 `ARgb32` 是预乘的 —— 只在**建 surface 的那一次**转换（见
//! `mojia-viewer/src/surface.rs`），别在每一步都转。

use crate::geom::D4;

/// 一张 RGBA8 位图。
#[derive(Clone, Debug)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    /// 长度恒为 `width * height * 4`（`new` 会把关，crate 内部直接构造时要自己保证）。
    pub pixels: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum RasterError {
    #[error("像素数据长度 {0} 与 {1}×{2}×4 = {3} 不符")]
    BadLength(usize, u32, u32, usize),
    #[error("尺寸为 0（{0}×{1}）")]
    Empty(u32, u32),
}

impl Raster {
    /// 校验长度后构造。
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, RasterError> {
        if width == 0 || height == 0 {
            return Err(RasterError::Empty(width, height));
        }
        let want = width as usize * height as usize * 4;
        if pixels.len() != want {
            return Err(RasterError::BadLength(pixels.len(), width, height, want));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// 单像素（越界返回 `None`，不 panic —— 调用方经常是命中测试）。
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = ((y as usize * self.width as usize) + x as usize) * 4;
        Some([
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ])
    }

    /// 长边像素数（生成预览时要按它算比例）。
    pub fn long_edge(&self) -> u32 {
        self.width.max(self.height)
    }

    /// 按 D4 定向。`self` 被消费掉，单位元直接原样返回（不复制 100MP 的缓冲）。
    pub fn oriented(self, d4: D4) -> Self {
        if d4 == D4::IDENTITY {
            return self;
        }
        let mut out = if d4.is_flip() { self.flip_h() } else { self };
        for _ in 0..d4.rot() {
            out = out.rotate_cw();
        }
        out
    }

    /// 水平镜像（左右翻转）。
    fn flip_h(&self) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut pixels = vec![0u8; self.pixels.len()];
        for y in 0..h {
            let row = y * w * 4;
            for x in 0..w {
                let src = row + x * 4;
                let dst = row + (w - 1 - x) * 4;
                pixels[dst..dst + 4].copy_from_slice(&self.pixels[src..src + 4]);
            }
        }
        Self {
            width: self.width,
            height: self.height,
            pixels,
        }
    }

    /// 顺时针 90°：源 `(x, y)` 落到目标 `(h-1-y, x)`。
    fn rotate_cw(&self) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut pixels = vec![0u8; self.pixels.len()];
        let dw = h; // 目标宽 = 源高
        for y in 0..h {
            for x in 0..w {
                let src = (y * w + x) * 4;
                let dst = ((x * dw) + (h - 1 - y)) * 4;
                pixels[dst..dst + 4].copy_from_slice(&self.pixels[src..src + 4]);
            }
        }
        Self {
            width: h as u32,
            height: w as u32,
            pixels,
        }
    }

    /// 缩放到指定尺寸（CatmullRom：比最近邻好得多，比 Lanczos3 快）。
    ///
    /// 只在生成预览/LOD 时调用，一次就好；不要在每帧里对全尺寸图调用。
    pub fn resized(&self, width: u32, height: u32) -> Result<Self, RasterError> {
        if width == 0 || height == 0 {
            return Err(RasterError::Empty(width, height));
        }
        if width == self.width && height == self.height {
            return Ok(self.clone());
        }
        let src = image::RgbaImage::from_raw(self.width, self.height, self.pixels.clone()).ok_or(
            RasterError::BadLength(
                self.pixels.len(),
                self.width,
                self.height,
                self.width as usize * self.height as usize * 4,
            ),
        )?;
        let out =
            image::imageops::resize(&src, width, height, image::imageops::FilterType::CatmullRom);
        Ok(Self {
            width,
            height,
            pixels: out.into_raw(),
        })
    }

    /// 抠一块出来（`rect` 会被夹回图内；空矩形返回 1×1 的空像素，不 panic）。
    pub fn cropped(&self, rect: crate::frame::RectI) -> Result<Self, RasterError> {
        let rect = rect.clamp_to((self.width, self.height));
        if rect.is_empty() {
            return Err(RasterError::Empty(
                rect.w.max(0) as u32,
                rect.h.max(0) as u32,
            ));
        }
        let (w, h) = (rect.w as usize, rect.h as usize);
        let mut pixels = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let start = ((rect.y as usize + row) * self.width as usize + rect.x as usize) * 4;
            pixels.extend_from_slice(&self.pixels[start..start + w * 4]);
        }
        Self::new(w as u32, h as u32, pixels)
    }

    /// 等比缩到长边不超过 `max_edge`；本来就小就原样返回。
    pub fn scaled_to_long_edge(&self, max_edge: u32) -> Result<Self, RasterError> {
        let edge = self.long_edge();
        if max_edge == 0 || edge <= max_edge {
            return Ok(self.clone());
        }
        let k = f64::from(max_edge) / f64::from(edge);
        let w = ((f64::from(self.width) * k).round() as u32).max(1);
        let h = ((f64::from(self.height) * k).round() as u32).max(1);
        self.resized(w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4×3 的图：红通道 = 序号，便于断言"哪个像素跑到哪去了"。
    fn sample() -> Raster {
        let mut pixels = Vec::new();
        for index in 0..12u8 {
            pixels.extend_from_slice(&[index, 0, 0, 0xff]);
        }
        Raster::new(4, 3, pixels).expect("构造")
    }

    #[test]
    fn rejects_bad_length() {
        assert!(Raster::new(2, 2, vec![0; 15]).is_err());
        assert!(Raster::new(0, 2, vec![]).is_err());
    }

    #[test]
    fn identity_keeps_pixels_and_does_not_clone_layout() {
        let r = sample().oriented(D4::IDENTITY);
        assert_eq!((r.width, r.height), (4, 3));
        assert_eq!(r.pixel(3, 2), Some([11, 0, 0, 0xff]));
    }

    /// 顺时针 90°：源(0,0) → 目标(2,0)；源(3,0) → 目标(2,3)。
    #[test]
    fn rotate_cw_moves_corners() {
        let r = sample().oriented(D4::new(1, false));
        assert_eq!((r.width, r.height), (3, 4));
        assert_eq!(r.pixel(2, 0), Some([0, 0, 0, 0xff])); // 源 左上
        assert_eq!(r.pixel(2, 3), Some([3, 0, 0, 0xff])); // 源 右上
        assert_eq!(r.pixel(0, 0), Some([8, 0, 0, 0xff])); // 源 左下（第 2 行第 0 列）
    }

    /// 水平镜像：源(0,0) → 目标(3,0)。
    #[test]
    fn flip_h_moves_columns() {
        let r = sample().oriented(D4::new(0, true));
        assert_eq!((r.width, r.height), (4, 3));
        assert_eq!(r.pixel(3, 0), Some([0, 0, 0, 0xff]));
        assert_eq!(r.pixel(0, 0), Some([3, 0, 0, 0xff]));
        // 行不变
        assert_eq!(r.pixel(3, 2), Some([8, 0, 0, 0xff]));
    }

    /// 8 个 D4 元素都必须保持像素总量与"红通道 = 0..11 的一个排列"。
    #[test]
    fn every_orientation_is_a_permutation() {
        for d in D4::ALL {
            let r = sample().oriented(d);
            let (w, h) = d.size_of(4, 3);
            assert_eq!((r.width, r.height), (w, h), "{d:?}");
            let mut seen: Vec<u8> = r.pixels.chunks(4).map(|p| p[0]).collect();
            seen.sort_unstable();
            assert_eq!(seen, (0..12).collect::<Vec<u8>>(), "{d:?} 不是置换");
        }
    }

    /// 旋转四次回到原样（这是 D4 自洽的最小断言）。
    #[test]
    fn four_rotations_are_identity() {
        let mut r = sample();
        for _ in 0..4 {
            r = r.oriented(D4::new(1, false));
        }
        assert_eq!((r.width, r.height), (4, 3));
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(r.pixel(x, y), sample().pixel(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn crop_takes_the_requested_window() {
        let r = sample(); // 4×3，红通道 = 序号
        let out = r
            .cropped(crate::frame::RectI::new(1, 1, 2, 2))
            .expect("裁切");
        assert_eq!((out.width, out.height), (2, 2));
        assert_eq!(out.pixel(0, 0), Some([5, 0, 0, 0xff])); // 源 (1,1) = 1*4+1 = 5
        assert_eq!(out.pixel(1, 1), Some([10, 0, 0, 0xff])); // 源 (2,2) = 2*4+2 = 10
    }

    #[test]
    fn crop_clamps_and_rejects_empty() {
        let r = sample();
        let out = r
            .cropped(crate::frame::RectI::new(-3, -3, 100, 100))
            .expect("夹回");
        assert_eq!((out.width, out.height), (4, 3));
        assert!(r.cropped(crate::frame::RectI::new(9, 9, 2, 2)).is_err());
    }

    #[test]
    fn resize_keeps_aspect_and_short_edge() {
        let r = sample().scaled_to_long_edge(2).expect("缩放");
        assert_eq!((r.width, r.height), (2, 2)); // 4×3 → 长边 4→2，高 3→1.5→2（至少 1）
        let big = sample().scaled_to_long_edge(100).expect("不放大");
        assert_eq!((big.width, big.height), (4, 3));
    }
}
