//! D4：旋转 90°·n 与（水平）翻转的合取。
//!
//! ## 为什么是群，不是 op 列表
//!
//! 旋转 90° 的整数倍与左右/上下翻转**组合起来仍然只有 8 种结果**（二面体群 D4），
//! 所以一张图的"朝向"可以存成 2 字节而不是一串操作：
//!
//! ```text
//! 旋转 90 → 裁切 → 再旋转 90
//!   顺序回放：裁切矩形记在"第 1 次旋转后"的坐标系里，第 2 次旋转后坐标系又变了，
//!             要么切错地方，要么得记住每一步的坐标系（撤销时更难）；
//!   D4：     朝向始终是一个元素，裁切永远记在"已定向"坐标系里（docs/24 §6.1）。
//! ```
//!
//! ## 约定
//!
//! 一个元素表示 **先做水平翻转（`flip`），再顺时针旋转 `rot` 个 90°**。
//! 坐标用单位正方形 `(u, v) ∈ [0,1]²`（左上为原点，v 向下），这样映射与像素尺寸无关，
//! 单测和 UI 命中测试可以共用同一份数学。

/// 取向元素：`flip` 先做，`rot` 后做（顺时针 90° 的次数，0..=3）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct D4 {
    rot: u8,
    flip: bool,
}

impl D4 {
    /// 原样。
    pub const IDENTITY: D4 = D4 {
        rot: 0,
        flip: false,
    };

    /// 8 个元素全在这里（测试与"旋转按钮"用）。
    pub const ALL: [D4; 8] = [
        D4 {
            rot: 0,
            flip: false,
        },
        D4 {
            rot: 1,
            flip: false,
        },
        D4 {
            rot: 2,
            flip: false,
        },
        D4 {
            rot: 3,
            flip: false,
        },
        D4 { rot: 0, flip: true },
        D4 { rot: 1, flip: true },
        D4 { rot: 2, flip: true },
        D4 { rot: 3, flip: true },
    ];

    /// 由（旋转次数，是否先翻转）构造；`rot` 自动折回 0..=3。
    pub const fn new(rot: u8, flip: bool) -> Self {
        Self { rot: rot % 4, flip }
    }

    /// EXIF `Orientation`（1..=8）→ 需要施加到像素上的变换。
    ///
    /// 注意这里的方向：EXIF 的 6 表示"照片是躺着存的，**显示时**要顺时针转 90°"，
    /// 所以它就是 [`D4 { rot: 1, flip: false }`](D4::new)。未知值按原样处理
    /// （EXIF 坏了不该让看图软件把图转歪）。
    pub const fn from_exif(orientation: u16) -> Self {
        match orientation {
            2 => D4::new(0, true),  // 水平镜像
            3 => D4::new(2, false), // 180°
            4 => D4::new(2, true),  // 垂直镜像 = 翻转 + 180°
            5 => D4::new(3, true),  // 沿主对角线转置
            6 => D4::new(1, false), // 顺时针 90°
            7 => D4::new(1, true),  // 沿副对角线转置
            8 => D4::new(3, false), // 逆时针 90°
            _ => D4::IDENTITY,      // 1 与非法值
        }
    }

    /// 顺时针 90° 的次数。
    pub const fn rot(self) -> u8 {
        self.rot
    }

    /// 是否先做水平翻转。
    pub const fn is_flip(self) -> bool {
        self.flip
    }

    /// 宽高是否互换（旋转奇数次）。
    pub const fn swaps_axes(self) -> bool {
        self.rot % 2 == 1
    }

    /// 组合：**先** `self`，**再** `next`。
    ///
    /// 用关系 `F·R = R⁻¹·F` 把 `next` 里的翻转推到左边，得到
    /// `rot = b ± a`、`flip = f ⊕ g`（推导见 `docs/24` §6.1）。
    pub const fn then(self, next: D4) -> Self {
        let a = self.rot as i32;
        let b = next.rot as i32;
        let rot = if next.flip { b - a } else { b + a };
        Self {
            // 不用 `rem_euclid`：它不在 `const fn` 的稳定集合里（rust-version 1.79）
            rot: (((rot % 4) + 4) % 4) as u8,
            flip: self.flip ^ next.flip,
        }
    }

    /// 逆元素：`d.then(d.inverse()) == D4::IDENTITY`。
    ///
    /// `flip` 是自逆的，`rot` 取补（`flip` 存在时旋转方向在复合后要按翻转后的坐标系算，
    /// 所以先翻转再取补 —— 具体由单测覆盖 8×8 全组合）。
    pub const fn inverse(self) -> Self {
        if self.flip {
            // (R^a F)⁻¹ = F⁻¹ R⁻ᵃ = F R⁻ᵃ = Rᵃ F
            Self {
                rot: self.rot,
                flip: true,
            }
        } else {
            Self {
                rot: (4 - self.rot) % 4,
                flip: false,
            }
        }
    }

    /// 单位坐标映射：`(u, v) ∈ [0,1]²` → 变换后的 `(u', v')`。
    pub fn map_unit(self, (u, v): (f64, f64)) -> (f64, f64) {
        let (mut u, mut v) = if self.flip { (1.0 - u, v) } else { (u, v) };
        for _ in 0..self.rot {
            // 顺时针 90°：左上 → 右上
            let (a, b) = (u, v);
            u = 1.0 - b;
            v = a;
        }
        (u, v)
    }

    /// base → oriented 的仿射矩阵，`[a, b, c, d, e, f]`，与 cairo 的 `Matrix` 同约定：
    /// `x' = a·x + c·y + e`、`y' = b·x + d·y + f`（**像素**坐标，不是单位坐标）。
    ///
    /// 由"翻转再做 `rot` 次顺时针 90°"逐步复合而来；单测会拿它和 [`D4::map_unit`]
    /// 逐点对账 —— 两套写法只要有一处不一致就会当场暴露。
    pub fn forward_matrix(self, base: (u32, u32)) -> [f64; 6] {
        let (mut w, mut h) = (f64::from(base.0), f64::from(base.1));
        let mut m = IDENTITY;
        if self.flip {
            // 水平镜像：x' = w - x
            m = compose(m, [-1.0, 0.0, 0.0, 1.0, w, 0.0]);
        }
        for _ in 0..self.rot {
            // 当前空间 (w,h) 顺时针 90° → (h,w)：x' = h - y、y' = x
            m = compose(m, [0.0, 1.0, -1.0, 0.0, h, 0.0]);
            std::mem::swap(&mut w, &mut h);
        }
        m
    }

    /// oriented → base（绘制时要从"成片"倒推回源像素，用这个）。
    pub fn inverse_matrix(self, base: (u32, u32)) -> [f64; 6] {
        invert(self.forward_matrix(base))
    }

    /// 像素尺寸映射：`(w, h)` → 变换后的 `(w', h')`。
    pub const fn size_of(self, w: u32, h: u32) -> (u32, u32) {
        if self.swaps_axes() {
            (h, w)
        } else {
            (w, h)
        }
    }
}

/// 单位矩阵。
const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// 先 `outer` 再 `inner`（即矩阵乘 `inner · outer`，与 cairo 的 CTM 复合顺序一致）。
fn compose(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    [
        inner[0] * outer[0] + inner[2] * outer[1],
        inner[1] * outer[0] + inner[3] * outer[1],
        inner[0] * outer[2] + inner[2] * outer[3],
        inner[1] * outer[2] + inner[3] * outer[3],
        inner[0] * outer[4] + inner[2] * outer[5] + inner[4],
        inner[1] * outer[4] + inner[3] * outer[5] + inner[5],
    ]
}

/// 2×3 仿射矩阵求逆。
fn invert(m: [f64; 6]) -> [f64; 6] {
    let det = m[0] * m[3] - m[1] * m[2];
    let inv_det = 1.0 / det;
    let a = m[3] * inv_det;
    let b = -m[1] * inv_det;
    let c = -m[2] * inv_det;
    let d = m[0] * inv_det;
    [a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    /// 8 个元素在同一组点上的像必须两两不同（否则说明表示有重复）。
    #[test]
    fn eight_distinct_elements() {
        let probes = [(0.0, 0.0), (1.0, 0.0), (0.3, 0.7), (1.0, 1.0)];
        for (i, a) in D4::ALL.iter().enumerate() {
            for b in &D4::ALL[i + 1..] {
                let same = probes.iter().all(|p| close(a.map_unit(*p), b.map_unit(*p)));
                assert!(!same, "{a:?} 与 {b:?} 是同一个变换");
            }
        }
    }

    /// `then` 必须等于"先做 self 再做 next"的函数复合（8×8 全组合）。
    #[test]
    fn then_is_function_composition() {
        let probes = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (0.25, 0.6), (1.0, 1.0)];
        for a in D4::ALL {
            for b in D4::ALL {
                for p in probes {
                    let want = b.map_unit(a.map_unit(p));
                    let got = a.then(b).map_unit(p);
                    assert!(close(got, want), "{a:?}.then({b:?}) 在 {p:?} 上错了");
                }
            }
        }
    }

    /// 逆元素：`d.then(d.inverse())` 与 `d.inverse().then(d)` 都是单位元。
    #[test]
    fn inverse_round_trips() {
        for d in D4::ALL {
            assert_eq!(d.then(d.inverse()), D4::IDENTITY, "{d:?}");
            assert_eq!(d.inverse().then(d), D4::IDENTITY, "{d:?}");
        }
    }

    /// 画布四个角：这是"转 90° 后哪边朝上"最直观的断言。
    #[test]
    fn exif_orientation_corners() {
        // source 的四角（左上, 右上, 右下, 左下）在变换后应该落在哪
        let tl = (0.0, 0.0);
        let tr = (1.0, 0.0);
        let br = (1.0, 1.0);
        let bl = (0.0, 1.0);
        let cases: [(u16, [(f64, f64); 4]); 8] = [
            (1, [tl, tr, br, bl]),
            (2, [tr, tl, bl, br]), // 水平镜像
            (3, [br, bl, tl, tr]), // 180°
            (4, [bl, br, tr, tl]), // 垂直镜像
            (5, [tl, bl, br, tr]), // 主对角线：左上不动，右上变左下
            (6, [tr, br, bl, tl]), // 顺时针 90°：源左上落到目标右上
            (7, [br, tr, tl, bl]), // 副对角线
            (8, [bl, tl, tr, br]), // 逆时针 90°：源左上落到目标左下
        ];
        for (orientation, want) in cases {
            let d = D4::from_exif(orientation);
            let src = [tl, tr, br, bl];
            for (i, p) in src.iter().enumerate() {
                assert!(
                    close(d.map_unit(*p), want[i]),
                    "orientation {orientation}（{d:?}）第 {i} 个角错了"
                );
            }
        }
    }

    #[test]
    fn exif_unknown_is_identity() {
        assert_eq!(D4::from_exif(0), D4::IDENTITY);
        assert_eq!(D4::from_exif(1), D4::IDENTITY);
        assert_eq!(D4::from_exif(9), D4::IDENTITY);
    }

    /// EXIF 1..=8 的 8 个值也必须两两不同 —— 一个映射写错会在这里立刻暴露。
    #[test]
    fn exif_values_are_distinct() {
        for a in 1..=8u16 {
            for b in (a + 1)..=8u16 {
                assert_ne!(
                    D4::from_exif(a),
                    D4::from_exif(b),
                    "orientation {a} 与 {b} 映射到了同一个变换"
                );
            }
        }
    }

    /// 矩阵必须与 `map_unit` 是同一个变换（8 个元素 × 若干点逐点对账）。
    ///
    /// 两套写法是**独立推导**的：矩阵来自"翻转 + 逐步四次 90° 复合"，
    /// `map_unit` 来自单位正方形上的直接公式。所以这个对账是真验证，不是自证。
    #[test]
    fn forward_matrix_agrees_with_map_unit() {
        let base = (40u32, 30u32);
        for d in D4::ALL {
            let m = d.forward_matrix(base);
            let (ow, oh) = d.size_of(base.0, base.1);
            for (px, py) in [
                (0.0, 0.0),
                (40.0, 0.0),
                (0.0, 30.0),
                (40.0, 30.0),
                (13.0, 7.0),
            ] {
                let x = m[0] * px + m[2] * py + m[4];
                let y = m[1] * px + m[3] * py + m[5];
                let (u, v) = d.map_unit((px / 40.0, py / 30.0));
                let (want_x, want_y) = (u * f64::from(ow), v * f64::from(oh));
                assert!(
                    (x - want_x).abs() < 1e-9 && (y - want_y).abs() < 1e-9,
                    "{d:?} 在 ({px},{py})：矩阵 ({x},{y})，map_unit ({want_x},{want_y})"
                );
            }
        }
    }

    /// 逆矩阵：`M⁻¹·M` 必须把每个角点映回原处。
    #[test]
    fn inverse_matrix_round_trips() {
        let base = (40u32, 30u32);
        for d in D4::ALL {
            let fwd = d.forward_matrix(base);
            let inv = d.inverse_matrix(base);
            for (px, py) in [
                (0.0, 0.0),
                (40.0, 0.0),
                (0.0, 30.0),
                (40.0, 30.0),
                (9.0, 21.0),
            ] {
                let ox = fwd[0] * px + fwd[2] * py + fwd[4];
                let oy = fwd[1] * px + fwd[3] * py + fwd[5];
                let bx = inv[0] * ox + inv[2] * oy + inv[4];
                let by = inv[1] * ox + inv[3] * oy + inv[5];
                assert!(
                    (bx - px).abs() < 1e-9 && (by - py).abs() < 1e-9,
                    "{d:?}：({px},{py}) → ({ox},{oy}) → ({bx},{by})"
                );
            }
        }
    }

    #[test]
    fn size_swaps_with_odd_rotation() {
        assert_eq!(D4::IDENTITY.size_of(4, 3), (4, 3));
        assert_eq!(D4::new(1, false).size_of(4, 3), (3, 4));
        assert_eq!(D4::new(2, false).size_of(4, 3), (4, 3));
        assert_eq!(D4::new(3, true).size_of(4, 3), (3, 4));
    }
}
