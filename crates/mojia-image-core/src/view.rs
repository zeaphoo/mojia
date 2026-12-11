//! 视图状态：缩放档位 + 平移 + 坐标换算。
//!
//! 为什么这能抽成纯逻辑：缩放/平移**不产生像素**，只产生一个仿射变换。
//! 把它抽出来之后，画布（cairo）、命中测试（V2 的裁切手柄/V3 的标注）、
//! 导出（同一套坐标）都调同一份数学，且可以在 `cargo test` 里断言。
//!
//! 约定：
//!
//! - `scale` 的单位是**逻辑像素/图像像素**（1.0 = 100%）。设备像素要再乘
//!   `Viewport::device_scale`（HiDPI）；
//! - `pan` 是**相对居中位置**的偏移（逻辑像素）。居中时 `pan == (0, 0)`，
//!   这样"适应窗口"与"居中"是同一条路径；
//! - 图像的显示原点（左上角在视口里的位置）由 [`View::origin`] 算出，永远只有它一个来源。

/// 视口（逻辑像素）+ 设备缩放因子。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
    /// HiDPI：设备像素 = 逻辑像素 × 这个值。
    pub device_scale: f64,
}

impl Viewport {
    pub fn new(width: f64, height: f64, device_scale: f64) -> Self {
        Self {
            width: width.max(1.0),
            height: height.max(1.0),
            device_scale: if device_scale > 0.0 {
                device_scale
            } else {
                1.0
            },
        }
    }

    /// 视口的长边（设备像素），LOD 选级用。
    pub fn long_edge_device(&self) -> f64 {
        self.width.max(self.height) * self.device_scale
    }
}

/// 缩放档位。`Fit` 会随窗口大小变化重算，`Custom` 不会。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    /// 适应窗口（不放大超过 100%，小图不会被拉成马赛克墙）
    Fit,
    /// 1:1
    Actual,
    /// 任意比例
    Custom(f64),
}

/// 缩放上下限：再放大像素就没意义了（32×），再缩小也看不清（1%）。
pub const MIN_SCALE: f64 = 0.01;
pub const MAX_SCALE: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: Zoom,
    /// 当前生效的比例（`Fit` 时是算出来的，其余是设定的）
    pub scale: f64,
    pub pan: (f64, f64),
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: Zoom::Fit,
            scale: 1.0,
            pan: (0.0, 0.0),
        }
    }
}

impl View {
    /// 适应窗口的比例：`min(vw/iw, vh/ih)`，且不超过 100%。
    pub fn fit_scale(image: (u32, u32), viewport: &Viewport) -> f64 {
        let (iw, ih) = (f64::from(image.0.max(1)), f64::from(image.1.max(1)));
        (viewport.width / iw)
            .min(viewport.height / ih)
            .min(1.0)
            .clamp(MIN_SCALE, MAX_SCALE)
    }

    /// 切换档位（`Fit` 立刻按当前视口算比例；`Custom` 会被夹到合法区间）。
    pub fn set_zoom(&mut self, zoom: Zoom, image: (u32, u32), viewport: &Viewport) {
        self.zoom = zoom;
        self.scale = match zoom {
            Zoom::Fit => Self::fit_scale(image, viewport),
            Zoom::Actual => 1.0,
            Zoom::Custom(scale) => scale.clamp(MIN_SCALE, MAX_SCALE),
        };
        self.clamp_pan(image, viewport);
    }

    /// 视口大小/图尺寸变了：`Fit` 重算，其余保持比例，最后统一夹紧平移。
    pub fn relayout(&mut self, image: (u32, u32), viewport: &Viewport) {
        if self.zoom == Zoom::Fit {
            self.scale = Self::fit_scale(image, viewport);
        }
        self.scale = self.scale.clamp(MIN_SCALE, MAX_SCALE);
        self.clamp_pan(image, viewport);
    }

    /// 以视口里的某个点（通常是光标）为锚点缩放：锚点下的**图像内容不动**。
    pub fn zoom_to(
        &mut self,
        new_scale: f64,
        anchor: (f64, f64),
        image: (u32, u32),
        viewport: &Viewport,
    ) {
        let new_scale = new_scale.clamp(MIN_SCALE, MAX_SCALE);
        if (new_scale - self.scale).abs() < f64::EPSILON {
            return;
        }
        // 锚点下的图像坐标（用旧比例算），缩放后它还要停在锚点上
        let image_point = self.to_image(anchor, image, viewport);
        self.scale = new_scale;
        self.zoom = Zoom::Custom(new_scale);
        let (iw, ih) = (f64::from(image.0), f64::from(image.1));
        let centred = (
            (viewport.width - iw * new_scale) / 2.0,
            (viewport.height - ih * new_scale) / 2.0,
        );
        self.pan = (
            anchor.0 - image_point.0 * new_scale - centred.0,
            anchor.1 - image_point.1 * new_scale - centred.1,
        );
        self.clamp_pan(image, viewport);
    }

    /// 按倍数缩放（滚轮/键盘/捏合都是它的包装）。
    pub fn zoom_by(
        &mut self,
        factor: f64,
        anchor: (f64, f64),
        image: (u32, u32),
        viewport: &Viewport,
    ) {
        self.zoom_to(self.scale * factor, anchor, image, viewport);
    }

    /// 平移。`Fit` 档位下平移没有意义（图整个在视口里），会被夹回 0。
    pub fn pan_by(&mut self, dx: f64, dy: f64, image: (u32, u32), viewport: &Viewport) {
        self.pan = (self.pan.0 + dx, self.pan.1 + dy);
        self.clamp_pan(image, viewport);
    }

    /// 把平移夹在合法范围：图比视口小的那一轴强制居中，大的那一轴不让边缘露出。
    pub fn clamp_pan(&mut self, image: (u32, u32), viewport: &Viewport) {
        let limit =
            |image: f64, viewport: f64| -> f64 { (image * self.scale - viewport).max(0.0) / 2.0 };
        let lx = limit(f64::from(image.0), viewport.width);
        let ly = limit(f64::from(image.1), viewport.height);
        self.pan = (self.pan.0.clamp(-lx, lx), self.pan.1.clamp(-ly, ly));
    }

    /// 图像左上角在视口里的位置（**唯一的**位置来源）。
    pub fn origin(&self, image: (u32, u32), viewport: &Viewport) -> (f64, f64) {
        let (iw, ih) = (f64::from(image.0), f64::from(image.1));
        (
            (viewport.width - iw * self.scale) / 2.0 + self.pan.0,
            (viewport.height - ih * self.scale) / 2.0 + self.pan.1,
        )
    }

    /// 视口坐标 → 图像像素坐标（V2/V3 的命中测试要用）。
    pub fn to_image(
        &self,
        point: (f64, f64),
        image: (u32, u32),
        viewport: &Viewport,
    ) -> (f64, f64) {
        let origin = self.origin(image, viewport);
        (
            (point.0 - origin.0) / self.scale,
            (point.1 - origin.1) / self.scale,
        )
    }

    /// 图像像素坐标 → 视口坐标。
    pub fn to_view(&self, point: (f64, f64), image: (u32, u32), viewport: &Viewport) -> (f64, f64) {
        let origin = self.origin(image, viewport);
        (
            point.0 * self.scale + origin.0,
            point.1 * self.scale + origin.1,
        )
    }

    /// 缩放百分比（状态栏显示，四舍五入到整数）。
    pub fn percent(&self) -> u32 {
        (self.scale * 100.0).round().max(1.0) as u32
    }

    /// 是否处于"适应窗口"档位（状态栏文案用）。
    pub fn is_fit(&self) -> bool {
        self.zoom == Zoom::Fit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Viewport {
        Viewport::new(1000.0, 700.0, 1.0)
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn fit_scale_takes_the_tighter_axis_and_never_enlarges() {
        // 宽图：受宽度限制
        assert!((View::fit_scale((2000, 500), &viewport()) - 0.5).abs() < 1e-9);
        // 高图：受高度限制
        assert!((View::fit_scale((500, 1400), &viewport()) - 0.5).abs() < 1e-9);
        // 小图不放大
        assert!((View::fit_scale((64, 64), &viewport()) - 1.0).abs() < 1e-9);
        // 恰好铺满
        assert!((View::fit_scale((1000, 700), &viewport()) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn fit_centres_the_image() {
        let mut view = View::default();
        view.set_zoom(Zoom::Fit, (2000, 1400), &viewport());
        assert!((view.scale - 0.5).abs() < 1e-9);
        // 1000×700 的图在 1000×700 视口里居中 → 原点 (0,0)
        assert!(close(view.origin((2000, 1400), &viewport()), (0.0, 0.0)));
        // 一半大小 → 居中留边
        assert!(close(view.origin((1000, 700), &viewport()), (250.0, 175.0)));
    }

    /// 缩放的锚点不变式：锚点下的图像内容必须停在原地。
    #[test]
    fn zoom_keeps_the_anchor_pinned() {
        let image = (4000, 3000);
        let vp = viewport();
        let mut view = View::default();
        view.set_zoom(Zoom::Custom(0.4), image, &vp);
        let anchors = [(0.0, 0.0), (1000.0, 700.0), (500.0, 350.0), (123.0, 456.0)];
        for anchor in anchors {
            let mut view = view;
            let before = view.to_image(anchor, image, &vp);
            view.zoom_by(1.7, anchor, image, &vp);
            let after = view.to_image(anchor, image, &vp);
            assert!(
                close(before, after),
                "锚点 {anchor:?}：{before:?} → {after:?}"
            );
        }
    }

    /// 连续放大再缩小回来，平移与比例应回到原处（数值上允许一点误差）。
    #[test]
    fn zoom_in_then_out_round_trips() {
        let image = (4000, 3000);
        let vp = viewport();
        let mut view = View::default();
        view.set_zoom(Zoom::Custom(0.5), image, &vp);
        view.pan_by(-100.0, 40.0, image, &vp);
        let (scale, pan) = (view.scale, view.pan);
        for _ in 0..8 {
            view.zoom_by(1.1, (500.0, 350.0), image, &vp);
        }
        for _ in 0..8 {
            view.zoom_by(1.0 / 1.1, (500.0, 350.0), image, &vp);
        }
        assert!((view.scale - scale).abs() < 1e-9);
        assert!(
            (view.pan.0 - pan.0).abs() < 1e-6 && (view.pan.1 - pan.1).abs() < 1e-6,
            "{:?} vs {pan:?}",
            view.pan
        );
    }

    #[test]
    fn pan_is_clamped_so_the_image_never_leaves_a_gap() {
        let image = (2000, 1400);
        let vp = viewport();
        let mut view = View::default();
        view.set_zoom(Zoom::Custom(1.0), image, &vp);
        // 图 2000×1400，视口 1000×700 → 每轴可平移 (2000-1000)/2 = 500 / 350
        view.pan_by(10_000.0, -10_000.0, image, &vp);
        assert!((view.pan.0 - 500.0).abs() < 1e-9, "{:?}", view.pan);
        assert!((view.pan.1 + 350.0).abs() < 1e-9, "{:?}", view.pan);
        // 原点不会跑到视口里
        let origin = view.origin(image, &vp);
        assert!(origin.0 <= 0.0 && origin.1 + 1400.0 * 1.0 >= 700.0);
    }

    #[test]
    fn image_smaller_than_viewport_is_always_centred() {
        let image = (300, 200);
        let vp = viewport();
        let mut view = View::default();
        view.set_zoom(Zoom::Actual, image, &vp);
        view.pan_by(300.0, 300.0, image, &vp);
        assert_eq!(view.pan, (0.0, 0.0));
        assert!(close(view.origin(image, &vp), (350.0, 250.0)));
    }

    #[test]
    fn coordinate_round_trip() {
        let image = (1234, 987);
        let vp = Viewport::new(800.0, 600.0, 2.0);
        let mut view = View::default();
        view.set_zoom(Zoom::Custom(1.3), image, &vp);
        view.pan_by(-37.0, 21.0, image, &vp);
        for point in [(0.0, 0.0), (800.0, 600.0), (401.5, 299.5)] {
            let image_point = view.to_image(point, image, &vp);
            let back = view.to_view(image_point, image, &vp);
            assert!(close(back, point), "{point:?} → {image_point:?} → {back:?}");
        }
    }

    #[test]
    fn relayout_keeps_custom_zoom_but_recomputes_fit() {
        let image = (4000, 3000);
        let small = Viewport::new(800.0, 600.0, 1.0);
        let big = Viewport::new(1600.0, 1200.0, 1.0);

        let mut fit = View::default();
        fit.set_zoom(Zoom::Fit, image, &small);
        let first = fit.scale;
        fit.relayout(image, &big);
        assert!((fit.scale - first * 2.0).abs() < 1e-9, "Fit 应该跟着视口变");

        let mut custom = View::default();
        custom.set_zoom(Zoom::Custom(0.75), image, &small);
        custom.relayout(image, &big);
        assert!((custom.scale - 0.75).abs() < 1e-9, "Custom 不该跟着变");
    }

    #[test]
    fn zoom_is_clamped_to_limits() {
        let image = (100, 100);
        let vp = viewport();
        let mut view = View::default();
        view.set_zoom(Zoom::Custom(1e9), image, &vp);
        assert!((view.scale - MAX_SCALE).abs() < 1e-9);
        view.set_zoom(Zoom::Custom(1e-9), image, &vp);
        assert!((view.scale - MIN_SCALE).abs() < 1e-9);
    }

    #[test]
    fn percent_reads_like_a_viewer() {
        let image = (4000, 3000);
        let mut view = View::default();
        view.set_zoom(Zoom::Actual, image, &viewport());
        assert_eq!(view.percent(), 100);
        view.set_zoom(Zoom::Fit, image, &viewport());
        // 4000×3000 在 1000×700 里：受高度限制 700/3000 = 23.3%
        assert_eq!(view.percent(), 23);
    }

    #[test]
    fn device_scale_shows_up_in_the_long_edge() {
        let vp = Viewport::new(800.0, 600.0, 2.0);
        assert!((vp.long_edge_device() - 1600.0).abs() < 1e-9);
    }
}
