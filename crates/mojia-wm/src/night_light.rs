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
