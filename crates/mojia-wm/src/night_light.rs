//! 夜灯：把色温换成一层"暖色叠加"。
//!
//! **这是近似，不是 LUT**。真正的夜灯要改输出的 gamma 曲线（每通道一条查找表，
//! 由 DRM CRTC 或渲染管线应用），那需要 DRM 后端；我们用 winit 后端，
//! 拿不到 gamma，所以在场景最上层叠一层半透明暖色。
//!
//! 近似的代价写清楚：叠加会整体抬亮（黑不再是纯黑），色温越低越明显。
//! 所以 alpha 上限压得比较小（0.3），宁可暖得不够，也不要糊成一片。
//!
//! 这个函数放在 `mojia-wm`（纯策略、可单测），合成器只负责把算出来的颜色画出来。

/// 中性色温：这个值及以上视为"不叠加"。
pub const NEUTRAL_K: u32 = 6500;

/// 色温下限（再低就不是夜灯而是滤镜了）。
pub const MIN_K: u32 = 1000;

/// 暖色的基色（色温最低时的目标色）。
const WARM: [f32; 3] = [1.0, 0.72, 0.45];

/// 最大不透明度（见模块注释：叠加会抬亮，别开太大）。
const MAX_ALPHA: f32 = 0.3;

/// 从 6500K 降到 2000K 时 alpha 从 0 线性升到 `MAX_ALPHA`。
const FULL_EFFECT_K: f32 = 2000.0;

/// 色温 → 叠加用的 RGBA（`None` = 不叠加）。
///
/// **返回值是预乘 alpha 的**（RGB 已经乘过 alpha）：Smithay 的 GLES 渲染器按
/// `ONE, ONE_MINUS_SRC_ALPHA` 混合，直接给未预乘的 `[1.0, 0.72, 0.45, 0.3]`
/// 会得到一整块不透明的橙色（踩过：屏幕直接变成纯橙）。
///
/// `temperature == 0` 也当成"关"：Shell 关闭夜灯时发 0，省得再传一个布尔。
pub fn night_light_tint(temperature: u32) -> Option<[f32; 4]> {
    if temperature == 0 || temperature >= NEUTRAL_K {
        return None;
    }
    let temperature = temperature.max(MIN_K);
    let ratio = ((NEUTRAL_K - temperature) as f32 / (NEUTRAL_K as f32 - FULL_EFFECT_K)).clamp(0.0, 1.0);
    let alpha = MAX_ALPHA * ratio;
    (alpha > 0.0).then_some([WARM[0] * alpha, WARM[1] * alpha, WARM[2] * alpha, alpha])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_and_zero_mean_off() {
        assert_eq!(night_light_tint(0), None);
        assert_eq!(night_light_tint(NEUTRAL_K), None);
        assert_eq!(night_light_tint(9000), None);
    }

    #[test]
    fn colder_is_warmer_and_more_opaque() {
        let cool = night_light_tint(5000).expect("5000K 应该有效");
        let warm = night_light_tint(2700).expect("2700K 应该有效");
        assert!(warm[3] > cool[3], "色温越低越不透明");
        // 2700K 在 6500→2000 的 0.84 处
        assert!((warm[3] - 0.3 * 0.844).abs() < 0.01, "alpha = {}", warm[3]);
    }

    #[test]
    fn alpha_is_capped() {
        // 1000K 以下不再更浓（否则就是滤镜了）
        let low = night_light_tint(MIN_K).expect("下限也有效");
        assert!(low[3] <= MAX_ALPHA + f32::EPSILON);
        assert_eq!(night_light_tint(1), Some(low));
    }

    #[test]
    fn tint_color_is_warm_and_premultiplied() {
        let tint = night_light_tint(2700).expect("2700K 应该有效");
        assert!(tint[0] > tint[1] && tint[1] > tint[2], "红 > 绿 > 蓝才是暖色");
        // 预乘：每个通道都不能超过 alpha，否则渲染器会当成不透明
        for channel in &tint[..3] {
            assert!(*channel <= tint[3] + f32::EPSILON, "通道 {channel} > alpha {}", tint[3]);
        }
    }
}

// ===========================================================================
// 真 gamma LUT（DRM 后端用）
// ===========================================================================
//
// 上面那个 `night_light_tint` 是"没有 gamma 通道时"的近似：在场景上叠一层暖色。
// 有 DRM master 之后可以改 CRTC 的 gamma 查找表 —— 那才是夜灯的正解：
// 不抬亮黑色、不影响对比度，只把白点往暖色挪。
//
// 这里只做**纯计算**（色温 → 三条 u16 查找表），怎么设进硬件由合成器负责。

/// 参考白点：这个色温下三条曲线完全相同（等于不改变画面）。
pub const GAMMA_NEUTRAL_K: u32 = 6500;

/// 把色温换算成 0..255 的"理想白点"（Tanner Helland 的黑体近似）。
///
/// 只用于算通道之间的**比例**，绝对值没有意义。
fn kelvin_to_rgb(kelvin: u32) -> [f32; 3] {
    let t = (kelvin.clamp(1000, 40000) as f32) / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_73 * (t - 60.0).powf(-0.133_204_76)
    };
    let green = if t <= 66.0 {
        99.470_8 * t.ln() - 161.119_57
    } else {
        288.122_16 * (t - 60.0).powf(-0.075_514_846)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    [
        red.clamp(0.0, 255.0),
        green.clamp(0.0, 255.0),
        blue.clamp(0.0, 255.0),
    ]
}

/// 每个通道的增益（相对 6500K 白点，最大值为 1）。
///
/// 6500K 返回 `[1.0, 1.0, 1.0]`；色温越低，绿/蓝衰减越多（画面越暖）。
pub fn gamma_gains(temperature: u32) -> [f32; 3] {
    let target = kelvin_to_rgb(temperature);
    let neutral = kelvin_to_rgb(GAMMA_NEUTRAL_K);
    let mut gains = [
        target[0] / neutral[0],
        target[1] / neutral[1],
        target[2] / neutral[2],
    ];
    // 归一化到最大值 1：只改色相，不改整体亮度（改亮度是"亮度"该管的事）
    let max = gains.iter().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        for gain in &mut gains {
            *gain /= max;
        }
    }
    gains
}

/// 生成三条 gamma 查找表（长度 = 显卡报告的 gamma size）。
///
/// `None` = 不需要改（色温为 0 或 >= 6500K），调用方应该把 LUT 复位成恒等曲线。
pub fn gamma_ramp(temperature: u32, size: usize) -> Option<Vec<[u16; 3]>> {
    if size == 0 || temperature == 0 || temperature >= GAMMA_NEUTRAL_K {
        return None;
    }
    let gains = gamma_gains(temperature);
    let steps = (size - 1).max(1) as f32;
    let mut ramp = Vec::with_capacity(size);
    for index in 0..size {
        let linear = index as f32 / steps;
        let channel = |gain: f32| -> [u16; 1] {
            [(linear * gain * f32::from(u16::MAX)).round().clamp(0.0, f32::from(u16::MAX)) as u16]
        };
        ramp.push([
            channel(gains[0])[0],
            channel(gains[1])[0],
            channel(gains[2])[0],
        ]);
    }
    Some(ramp)
}

#[cfg(test)]
mod gamma_tests {
    use super::*;

    #[test]
    fn neutral_temperature_needs_no_ramp() {
        assert!(gamma_ramp(0, 256).is_none());
        assert!(gamma_ramp(GAMMA_NEUTRAL_K, 256).is_none());
        assert!(gamma_ramp(9000, 256).is_none());
    }

    #[test]
    fn neutral_gains_are_identity() {
        let gains = gamma_gains(GAMMA_NEUTRAL_K);
        for gain in gains {
            assert!((gain - 1.0).abs() < 0.02, "gain = {gain}");
        }
    }

    #[test]
    fn warmer_keeps_red_drops_blue() {
        let gains = gamma_gains(2700);
        assert!((gains[0] - 1.0).abs() < 0.01, "红通道应该是 1，实际 {}", gains[0]);
        assert!(gains[2] < 0.75, "蓝通道应该明显衰减，实际 {}", gains[2]);
        assert!(gains[1] < gains[0] && gains[1] > gains[2], "顺序：r > g > b");
    }

    #[test]
    fn ramp_is_monotonic_and_full_range() {
        let ramp = gamma_ramp(3000, 64).expect("3000K 应该有 LUT");
        assert_eq!(ramp.len(), 64);
        assert_eq!(ramp[0], [0, 0, 0], "起点是黑");
        assert_eq!(ramp[63][0], u16::MAX, "红通道到顶（增益被归一化成 1）");
        for pair in ramp.windows(2) {
            assert!(pair[1][0] >= pair[0][0], "红通道单调不减");
            assert!(pair[1][2] >= pair[0][2], "蓝通道单调不减");
        }
        // 同一位置，暖色下蓝 < 绿 < 红
        let mid = ramp[32];
        assert!(mid[2] < mid[1] && mid[1] < mid[0], "mid = {mid:?}");
    }
}
