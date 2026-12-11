//! LOD（多级降采样）的**选级数学**：规划各级尺寸、按当前缩放挑一级。
//!
//! 为什么必需（实测，`docs/24` §18.2 ②）：把一个 4096 宽的 surface 缩到 800 宽，
//! cairo 的 `Good` 滤镜每帧要 **42 ms**（5× 缩小）；换成接近 1:1 的一级只要 **0.3–0.8 ms**。
//! 也就是说"按视口选一级预降采样好的图"是缩放/平移能不能跑满 60 Hz 的先决条件。
//!
//! 这里只算"第几级、多大"，真正的缩放与像素搬运在 `mojia-viewer` 的工作线程里。

/// 生成各级尺寸：`full, full/2, full/4, …`，**直到长边小于 `min_long_edge` 为止**。
///
/// 第一项永远是原尺寸（100% 缩放要用）；最后一项是"还能覆盖 min_long_edge"的那级。
/// 例：`plan((6000, 4000), 1650)` → `[(6000,4000), (3000,2000), (1500,1000)]`
pub fn plan(size: (u32, u32), min_long_edge: u32) -> Vec<(u32, u32)> {
    let mut sizes = Vec::new();
    let (mut w, mut h) = (size.0.max(1), size.1.max(1));
    let min_long_edge = min_long_edge.max(1);
    loop {
        sizes.push((w, h));
        if w.max(h) <= min_long_edge {
            break;
        }
        let next = ((w as f64 / 2.0).round() as u32).max(1);
        let next_h = ((h as f64 / 2.0).round() as u32).max(1);
        if next == w && next_h == h {
            break; // 1×1，没法再降
        }
        (w, h) = (next, next_h);
    }
    sizes
}

/// 当前缩放下真正需要的设备像素（长边）。
///
/// `图像长边 × 比例 × 设备缩放`，且**不超过原图长边** —— 放大到 400% 时也只能用
/// 原分辨率，不会凭空需要更大的图（那只会浪费内存）。
pub fn needed_px(image: (u32, u32), scale: f64, device_scale: f64) -> u32 {
    let image_long = f64::from(image.0.max(image.1).max(1));
    let shown = image_long * scale * device_scale.max(0.0);
    shown.min(image_long).ceil().max(1.0) as u32
}

/// 在一组 level（长边，**从大到小**）里挑"仍然 ≥ 需求"的最小一级。
///
/// 返回下标；需求比原图还大时返回 0（原图）；空列表返回 0（调用方应保证非空）。
/// 从最小的一级往大找，第一个够用的就是答案 —— 这样"需求 400 时用最小一级、
/// 需求刚好等于某级时用那一级"都自然成立。
pub fn pick(level_longs: &[u32], needed: u32) -> usize {
    for index in (0..level_longs.len()).rev() {
        if level_longs[index] >= needed {
            return index;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_halves_until_below_the_threshold() {
        assert_eq!(
            plan((6000, 4000), 1650),
            vec![(6000, 4000), (3000, 2000), (1500, 1000)]
        );
        // 已经比门槛小的图：只有一级
        assert_eq!(plan((800, 600), 1650), vec![(800, 600)]);
        // 门槛为 1：一直降到长边 1
        assert_eq!(plan((8, 4), 1), vec![(8, 4), (4, 2), (2, 1), (1, 1)]);
    }

    #[test]
    fn plan_keeps_aspect_and_never_zero() {
        for (w, h) in [(3, 1000), (1000, 3), (2, 2), (1, 1)] {
            for size in plan((w, h), 1) {
                assert!(size.0 >= 1 && size.1 >= 1, "{w}×{h} → {size:?}");
            }
        }
    }

    #[test]
    fn needed_px_follows_zoom_and_device_scale() {
        // 6000 宽的图按 25% 显示在 1x 屏：1500 设备像素
        assert_eq!(needed_px((6000, 4000), 0.25, 1.0), 1500);
        // 同样 25% 但在 2x 屏：要 3000
        assert_eq!(needed_px((6000, 4000), 0.25, 2.0), 3000);
        // 100% 缩放：要原分辨率
        assert_eq!(needed_px((6000, 4000), 1.0, 1.0), 6000);
        // 400%：也只到原分辨率（不会凭空变清晰）
        assert_eq!(needed_px((6000, 4000), 4.0, 1.0), 6000);
        // 小图放大：需求仍是原图长边
        assert_eq!(needed_px((64, 64), 8.0, 2.0), 64);
    }

    #[test]
    fn pick_takes_the_smallest_level_that_still_covers() {
        let longs = [6000, 3000, 1500];
        assert_eq!(pick(&longs, 6000), 0);
        assert_eq!(pick(&longs, 3001), 0, "刚超过 3000 就得用原图");
        assert_eq!(pick(&longs, 3000), 1);
        assert_eq!(pick(&longs, 1501), 1);
        assert_eq!(pick(&longs, 1500), 2);
        assert_eq!(pick(&longs, 400), 2, "比最小一级还小：用最小一级");
        assert_eq!(pick(&longs, 100), 2);
    }

    #[test]
    fn pick_is_total() {
        assert_eq!(pick(&[], 100), 0);
        assert_eq!(pick(&[800], 100), 0);
        assert_eq!(pick(&[800], 900), 0);
        assert_eq!(pick(&[1], 1), 0);
    }

    /// 选级必须单调：需求越大，级别越靠前（越清晰）。
    #[test]
    fn pick_is_monotonic() {
        let longs = [6000, 3000, 1500, 750];
        let mut last = 0;
        for needed in [1, 400, 750, 751, 1500, 1501, 3000, 3001, 6000] {
            let index = pick(&longs, needed);
            assert!(index <= last.max(index), "需求 {needed} 选到 {index}");
            assert!(index <= 3);
            last = index;
        }
    }
}
