//! 遮挡（马赛克 / 模糊）：**唯一真的动源像素**的标注。
//!
//! ## 为什么单独一个模块
//!
//! 别的标注都是"往图上画东西"，只有遮挡是"把图上的东西毁掉"。它是**安全性功能**：
//! 用户拿它盖住身份证号、车牌、聊天记录，盖不住就等于泄露。所以：
//!
//! 1. 算法只作用在**全分辨率源像素**上（导出/复制时），不拿屏幕上的 LOD 缓存凑数；
//! 2. 实现是纯函数（`&mut Raster`），能单测"信息真的没了"（见测试 `mosaic_destroys_detail`）；
//! 3. 屏幕上的预览走同一份代码（`mojia-viewer` 里把当前 LOD 的区域抠出来跑一遍再贴回去），
//!    所以"看到的"和"导出的"在原理上是同一个变换，只是分辨率不同。
//!
//! ## 两种样式的取舍
//!
//! | 样式 | 做法 | 安全性 |
//! |---|---|---|
//! | 马赛克 | 每 `block×block` 取**均值**后填成纯色块 | 稳：信息含量塌到 `1/block²` |
//! | 模糊 | 可分离盒式模糊（3 遍近似高斯） | 弱一些：大字号/高对比内容仍可能读出来 |
//!
//! 所以默认样式是马赛克；模糊作为"看着更自然"的选项（`docs/24` §8.3）。

use crate::frame::RectI;
use crate::mark::RedactStyle;
use crate::raster::Raster;

/// 按样式抹掉 `rect` 里的内容（`rect` 会被夹回图内）。
pub fn apply(raster: &mut Raster, rect: RectI, style: RedactStyle) {
    match style {
        RedactStyle::Mosaic { block } => mosaic(raster, rect, block),
        RedactStyle::Blur { radius } => blur(raster, rect, radius),
    }
}

/// 马赛克：每 `block×block` 一个色块（块内取均值）。
///
/// `block` 会夹到 ≥ 2（1 就是原样，没有遮挡意义）。
pub fn mosaic(raster: &mut Raster, rect: RectI, block: u32) {
    let region = rect.clamp_to((raster.width, raster.height));
    if region.is_empty() {
        return;
    }
    let block = block.max(2) as usize;
    let (x0, y0) = (region.x as usize, region.y as usize);
    let (w, h) = (region.w as usize, region.h as usize);
    let stride = raster.width as usize * 4;

    let mut by = 0;
    while by < h {
        let bh = block.min(h - by);
        let mut bx = 0;
        while bx < w {
            let bw = block.min(w - bx);
            // 块内均值（按 8 位通道累加，块很小不会溢出 u32）
            let mut sums = [0u32; 4];
            let count = (bw * bh) as u32;
            for row in 0..bh {
                let start = (y0 + by + row) * stride + (x0 + bx) * 4;
                for col in 0..bw {
                    let i = start + col * 4;
                    for (sum, value) in sums.iter_mut().zip(&raster.pixels[i..i + 4]) {
                        *sum += u32::from(*value);
                    }
                }
            }
            let mean = [
                (sums[0] / count) as u8,
                (sums[1] / count) as u8,
                (sums[2] / count) as u8,
                (sums[3] / count) as u8,
            ];
            for row in 0..bh {
                let start = (y0 + by + row) * stride + (x0 + bx) * 4;
                for col in 0..bw {
                    let i = start + col * 4;
                    raster.pixels[i..i + 4].copy_from_slice(&mean);
                }
            }
            bx += bw;
        }
        by += bh;
    }
}

/// 盒式模糊：横向 + 纵向各扫一遍（`passes` 遍近似高斯）。`radius` 是像素数，钳到 1..=64。
pub fn blur(raster: &mut Raster, rect: RectI, radius: u32) {
    let region = rect.clamp_to((raster.width, raster.height));
    if region.is_empty() {
        return;
    }
    let radius = radius.clamp(1, 64) as i32;
    // 两遍盒式（三角形核）已经看不出"方块感"，还比真高斯便宜得多
    for _ in 0..2 {
        box_blur_horizontal(raster, region, radius);
        box_blur_vertical(raster, region, radius);
    }
}

fn box_blur_horizontal(raster: &mut Raster, region: RectI, radius: i32) {
    let stride = raster.width as usize * 4;
    let row_len = region.w as usize * 4;
    let mut scratch = vec![0u8; row_len];
    for row in 0..region.h {
        let y = (region.y + row) as usize;
        let start = y * stride + region.x as usize * 4;
        let line = &raster.pixels[start..start + row_len];
        for col in 0..region.w as usize {
            let mut sums = [0u32; 4];
            let mut count = 0u32;
            for delta in -radius..=radius {
                let index = (col as i32 + delta).clamp(0, region.w - 1) as usize;
                let i = index * 4;
                for (sum, value) in sums.iter_mut().zip(&line[i..i + 4]) {
                    *sum += u32::from(*value);
                }
                count += 1;
            }
            for (channel, sum) in sums.iter().enumerate() {
                scratch[col * 4 + channel] = (sum / count) as u8;
            }
        }
        raster.pixels[start..start + row_len].copy_from_slice(&scratch);
    }
}

fn box_blur_vertical(raster: &mut Raster, region: RectI, radius: i32) {
    let stride = raster.width as usize * 4;
    let col_len = region.h as usize * 4;
    let mut scratch = vec![0u8; col_len];
    for col in 0..region.w as usize {
        // 先把一整列拷出来，模糊完再写回去（避免读到自己刚写过的值）
        for row in 0..region.h as usize {
            let y = (region.y + row as i32) as usize;
            let i = y * stride + (region.x as usize + col) * 4;
            scratch[row * 4..row * 4 + 4].copy_from_slice(&raster.pixels[i..i + 4]);
        }
        let column: Vec<[u8; 4]> = scratch
            .chunks_exact(4)
            .map(|px| [px[0], px[1], px[2], px[3]])
            .collect();
        for row in 0..region.h as usize {
            let mut sums = [0u32; 4];
            let mut count = 0u32;
            for delta in -radius..=radius {
                let index = (row as i32 + delta).clamp(0, region.h - 1) as usize;
                for (sum, value) in sums.iter_mut().zip(column[index]) {
                    *sum += u32::from(value);
                }
                count += 1;
            }
            let y = (region.y + row as i32) as usize;
            let i = y * stride + (region.x as usize + col) * 4;
            for (channel, sum) in sums.iter().enumerate() {
                raster.pixels[i + channel] = (sum / count) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一张"有细节"的图：区域里是 1px 黑白竖条纹（模拟文字/车牌），区域外是纯色。
    fn striped(width: u32, height: u32) -> Raster {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let value = if (20..80).contains(&x) && (20..80).contains(&y) && x % 2 == 0 {
                    0xff
                } else if (20..80).contains(&x) && (20..80).contains(&y) {
                    0x00
                } else {
                    0x40
                };
                pixels.extend_from_slice(&[value, value, value, 0xff]);
            }
        }
        Raster::new(width, height, pixels).expect("构造")
    }

    /// 区域里塞满"每像素都不同"的内容（模拟真实照片的纹理）。
    fn noisy(width: u32, height: u32) -> Raster {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let inside = (20..80).contains(&x) && (20..80).contains(&y);
                let value = if inside {
                    ((x * 37 + y * 11) % 256) as u8
                } else {
                    0x40
                };
                pixels.extend_from_slice(&[value, value.wrapping_add(7), value, 0xff]);
            }
        }
        Raster::new(width, height, pixels).expect("构造")
    }

    fn region_of(raster: &Raster, rect: RectI) -> Vec<[u8; 4]> {
        let mut out = Vec::new();
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                out.push(raster.pixel(x as u32, y as u32).expect("图内"));
            }
        }
        out
    }

    /// 马赛克：块内必须完全一致，且**每个块的取值都不是原来那些条纹**。
    #[test]
    fn mosaic_destroys_detail() {
        let mut raster = striped(100, 100);
        let rect = RectI::new(20, 20, 60, 60);
        mosaic(&mut raster, rect, 8);

        // 块内一致
        for by in (20..80).step_by(8) {
            for bx in (20..80).step_by(8) {
                let first = raster.pixel(bx as u32, by as u32).expect("图内");
                for y in by..(by + 8).min(80) {
                    for x in bx..(bx + 8).min(80) {
                        assert_eq!(raster.pixel(x as u32, y as u32), Some(first), "({x},{y})");
                    }
                }
                // 条纹是 0/255，均值必然介于两者之间 → 原来的细节没了
                assert!(
                    first[0] > 0 && first[0] < 255,
                    "块值 {} 说明还有原始像素活着",
                    first[0]
                );
            }
        }
        // 区域外不能被动过
        assert_eq!(raster.pixel(10, 10), Some([0x40, 0x40, 0x40, 0xff]));
    }

    /// 信息含量确实塌了：区域内的不同取值个数应该 ≤ 块数。
    #[test]
    fn mosaic_collapses_distinct_values() {
        let mut raster = noisy(100, 100);
        let rect = RectI::new(20, 20, 60, 60);
        let before: std::collections::HashSet<[u8; 4]> =
            region_of(&raster, rect).into_iter().collect();
        mosaic(&mut raster, rect, 10);
        let after: std::collections::HashSet<[u8; 4]> =
            region_of(&raster, rect).into_iter().collect();
        assert!(before.len() > 4, "样例本身要有细节：{}", before.len());
        assert!(
            after.len() <= 36,
            "6×6 个块最多 36 种取值，实际 {}",
            after.len()
        );
    }

    /// 模糊：单点亮点会被摊平（周围像素被抬起来，中心值掉下来）。
    #[test]
    fn blur_spreads_a_bright_pixel() {
        let mut raster = Raster::new(40, 40, [0, 0, 0, 255].repeat(1600)).expect("构造");
        let center = (20u32, 20u32);
        let i = ((center.1 * 40 + center.0) * 4) as usize;
        raster.pixels[i..i + 4].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);

        blur(&mut raster, RectI::new(10, 10, 20, 20), 3);
        let after_center = raster.pixel(center.0, center.1).expect("图内")[0];
        let after_neighbour = raster.pixel(22, 20).expect("图内")[0];
        assert!(after_center < 0xff, "中心应该被摊薄，实际 {after_center}");
        assert!(
            after_neighbour > 0,
            "邻居应该被点亮，实际 {after_neighbour}"
        );
    }

    #[test]
    fn blur_is_identity_on_flat_areas() {
        let mut raster = Raster::new(20, 20, [0x33, 0x44, 0x55, 0xff].repeat(400)).expect("构造");
        blur(&mut raster, RectI::new(0, 0, 20, 20), 5);
        for pixel in raster.pixels.chunks_exact(4) {
            assert_eq!(pixel, &[0x33, 0x44, 0x55, 0xff], "纯色区域模糊后应该不变");
        }
    }

    #[test]
    fn region_is_clamped_and_tiny_rects_survive() {
        let mut raster = striped(30, 30);
        // 越界的区域不能 panic
        mosaic(&mut raster, RectI::new(-10, -10, 100, 100), 8);
        blur(&mut raster, RectI::new(25, 25, 100, 100), 4);
        // 1×1 的区域也不能坏
        mosaic(&mut raster, RectI::new(5, 5, 1, 1), 8);
        blur(&mut raster, RectI::new(5, 5, 1, 1), 4);
        // 空区域直接跳过
        mosaic(&mut raster, RectI::new(5, 5, 0, 0), 8);
    }

    #[test]
    fn apply_dispatches_by_style() {
        let mut a = striped(60, 60);
        let mut b = striped(60, 60);
        apply(
            &mut a,
            RectI::new(20, 20, 20, 20),
            RedactStyle::Mosaic { block: 8 },
        );
        mosaic(&mut b, RectI::new(20, 20, 20, 20), 8);
        assert_eq!(a.pixels, b.pixels);

        apply(
            &mut a,
            RectI::new(20, 20, 20, 20),
            RedactStyle::Blur { radius: 4 },
        );
        blur(&mut b, RectI::new(20, 20, 20, 20), 4);
        assert_eq!(a.pixels, b.pixels);
    }
}
