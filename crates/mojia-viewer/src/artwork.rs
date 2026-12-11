//! 工作线程侧：把解码出的 `Raster` 加工成**可以零拷贝交给 cairo** 的各级像素。
//!
//! ## 两个关键决定
//!
//! 1. **预乘 + 字节序转换在 worker 里做完**，主线程只做 `ImageSurface::create_for_data`
//!    （零拷贝接管这块内存）。24MP 图全套 LOD 的转换约 130 MB，放主线程会造成
//!    可感知的卡顿；放 worker 里则完全是并行的。
//! 2. **LOD 只降采样一次**（worker 里），运行时按视口选级（`core::lod::pick`）。
//!    实测依据：5× 缩小的每帧成本 42 ms，接近 1:1 的 0.3 ms（`docs/24` §18.2 ②）。

use gtk::cairo;
use mojia_image_core::decode::Media;
use mojia_image_core::lod;
use mojia_image_core::Raster;

/// 一级 LOD：尺寸 + `ARgb32` 布局的字节（小端 BGRA、**已预乘**）。
#[derive(Clone)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// 有没有非不透明像素。没什么就用不着画棋盘格（见 `canvas::draw`）。
    pub has_alpha: bool,
}

/// 工作线程产出的成品（纯数据，`Send`）。
pub struct Artwork {
    pub media: Media,
    /// 从大到小；`levels[0]` 永远是原分辨率。
    pub levels: Vec<Level>,
}

impl std::fmt::Debug for Artwork {
    /// 只打尺寸与级数：`Media` 里没有像素，但 `levels` 有几 MB，
    /// 直接 `derive(Debug)` 会让任何一句 `{:?}` 刷出几 MB 日志（V0 踩过）。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Artwork")
            .field("path", &self.media.path)
            .field("size", &self.size())
            .field("levels", &self.long_edges())
            .finish()
    }
}

impl Artwork {
    /// 各级长边（`lod::pick` 的输入）。
    pub fn long_edges(&self) -> Vec<u32> {
        self.levels.iter().map(|l| l.width.max(l.height)).collect()
    }

    pub fn size(&self) -> (u32, u32) {
        self.levels
            .first()
            .map(|l| (l.width, l.height))
            .unwrap_or((1, 1))
    }

    /// 这套像素一共占多少字节（内存预算/日志用）。
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.bgra.len()).sum()
    }
}

/// 当前图：全分辨率 + 降采样到 `min_long_edge` 为止的各级。
///
/// `min_long_edge` 由调用方按视口算（`viewport_long_device` 的量级），
/// 这样"4K 屏 + 2x"与"1080p"生成出来的级数不同，但都不会多存用不上的像素。
pub fn prepare(media: Media, raster: Raster, min_long_edge: u32) -> Artwork {
    let mut current = raster;
    let sizes = lod::plan((current.width, current.height), min_long_edge);
    let mut levels: Vec<Level> = Vec::with_capacity(sizes.len());
    levels.push(Level::from_raster(&current));
    // 逐级减半：从**上一级**缩（mipmap 的常规做法），比每次都从全尺寸缩少两次大拷贝
    for size in sizes.iter().skip(1) {
        match current.resized(size.0, size.1) {
            Ok(small) => {
                levels.push(Level::from_raster(&small));
                current = small;
            }
            Err(err) => {
                tracing::warn!(?err, "降采样失败，只保留已有的级");
                break;
            }
        }
    }
    Artwork { media, levels }
}

/// 只要一级（缩略图 / 相邻预载）：缩到 `max_long_edge` 以内。
///
/// 为什么预载不生成全套：预载的目的是"翻到下一张时立刻有东西可看"，
/// 一级 2048 的预览约 11 MB（24MP 源），而全套 LOD 要 130 MB —— 存不起。
pub fn prepare_preview(media: Media, raster: Raster, max_long_edge: u32) -> Artwork {
    let small = if raster.long_edge() <= max_long_edge {
        raster
    } else {
        match raster.scaled_to_long_edge(max_long_edge) {
            Ok(small) => small,
            Err(err) => {
                tracing::warn!(?err, "预载缩略失败，退回原尺寸");
                raster
            }
        }
    };
    Artwork {
        media,
        levels: vec![Level::from_raster(&small)],
    }
}

impl Level {
    /// 从 `Raster` 造一级（预乘 + 字节序）。
    pub fn from_raster(raster: &Raster) -> Self {
        Self {
            width: raster.width,
            height: raster.height,
            bgra: premultiplied_bgra(raster),
            has_alpha: has_alpha(raster),
        }
    }

    /// 零拷贝变成 cairo surface（`create_for_data` 接管这块 `Vec`）。
    pub fn into_surface(self) -> Option<cairo::ImageSurface> {
        let stride = (self.width as usize * 4) as i32;
        cairo::ImageSurface::create_for_data(
            self.bgra,
            cairo::Format::ARgb32,
            self.width as i32,
            self.height as i32,
            stride,
        )
        .ok()
    }
}

/// 有非不透明像素吗（JPEG 之类整张都不透明，提前短路不了，但扫描本身很便宜）。
pub fn has_alpha(raster: &Raster) -> bool {
    raster.pixels.chunks_exact(4).any(|px| px[3] != 0xff)
}

/// 非预乘 RGBA8 → cairo `ARgb32` 的字节序（小端 BGRA）+ 预乘。
pub fn premultiplied_bgra(raster: &Raster) -> Vec<u8> {
    let mut out = vec![0u8; raster.pixels.len()];
    for (src, dst) in raster.pixels.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let a = u32::from(src[3]);
        if a == 0 {
            continue; // 全透明：预乘后必为 0，省掉三次乘法
        }
        let mul = |c: u8| -> u8 {
            if a == 255 {
                c
            } else {
                ((u32::from(c) * a + 127) / 255) as u8
            }
        };
        dst[0] = mul(src[2]);
        dst[1] = mul(src[1]);
        dst[2] = mul(src[0]);
        dst[3] = src[3];
    }
    out
}

/// 主线程侧的成品：各级已经包成 cairo surface。
pub struct Painted {
    pub levels: Vec<PaintedLevel>,
    pub size: (u32, u32),
    pub media: Media,
    /// 需要画棋盘格吗（源图有透明像素时才是 true）
    pub has_alpha: bool,
    longs: Vec<u32>,
}

pub struct PaintedLevel {
    pub surface: cairo::ImageSurface,
    pub width: u32,
    pub height: u32,
}

impl Painted {
    /// 在主线程调用（cairo surface 只能在建它的线程用）。
    pub fn new(artwork: Artwork) -> Option<Self> {
        let size = artwork.size();
        let longs = artwork.long_edges();
        let has_alpha = artwork.levels.first().map(|l| l.has_alpha).unwrap_or(false);
        let mut levels = Vec::with_capacity(artwork.levels.len());
        for level in artwork.levels {
            let (width, height) = (level.width, level.height);
            let surface = level.into_surface()?;
            levels.push(PaintedLevel {
                surface,
                width,
                height,
            });
        }
        if levels.is_empty() {
            return None;
        }
        Some(Self {
            levels,
            size,
            media: artwork.media,
            has_alpha,
            longs,
        })
    }

    /// 按"需要的设备像素"选一级，返回（下标，该级）。
    pub fn pick(&self, needed_px: u32) -> (usize, &PaintedLevel) {
        let index = lod::pick(&self.longs, needed_px);
        (index, &self.levels[index])
    }

    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    /// 各级长边（自检/实验里打印用）。
    pub fn level_longs(&self) -> &[u32] {
        &self.longs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster(w: u32, h: u32) -> Raster {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[(x * 3) as u8, (y * 5) as u8, 0x40, 0xff]);
            }
        }
        Raster::new(w, h, pixels).expect("构造")
    }

    #[test]
    fn premultiply_keeps_opaque_pixels_and_swaps_channels() {
        let r = Raster::new(2, 1, vec![0x11, 0x22, 0x33, 0xff, 1, 2, 3, 0xff]).expect("构造");
        let bgra = premultiplied_bgra(&r);
        assert_eq!(&bgra[0..4], &[0x33, 0x22, 0x11, 0xff]);
        assert_eq!(&bgra[4..8], &[3, 2, 1, 0xff]);
    }

    #[test]
    fn premultiply_handles_transparency() {
        let r =
            Raster::new(2, 1, vec![0xff, 0xff, 0xff, 0x00, 0xff, 0x00, 0x00, 0x80]).expect("构造");
        let bgra = premultiplied_bgra(&r);
        assert_eq!(&bgra[0..4], &[0, 0, 0, 0], "全透明必须清零");
        // 红色 50%：R 预乘到 128，B/G 为 0
        assert_eq!(bgra[4], 0);
        assert_eq!(bgra[5], 0);
        assert!((i32::from(bgra[6]) - 128).abs() <= 1);
        assert_eq!(bgra[7], 0x80);
    }

    /// 各级的尺寸必须严格按 `lod::plan`，且第一级是原尺寸。
    #[test]
    fn prepare_builds_the_planned_levels() {
        let media = fake_media();
        let art = prepare(media, raster(400, 300), 100);
        let longs = art.long_edges();
        assert_eq!(longs, vec![400, 200, 100]);
        assert_eq!(art.size(), (400, 300));
        assert_eq!(art.levels[1].width, 200);
        assert_eq!(art.levels[2].height, 75);
        // 字节数 = 各级面积之和 × 4
        let expect = (400 * 300 + 200 * 150 + 100 * 75) * 4;
        assert_eq!(art.bytes(), expect);
    }

    #[test]
    fn prepare_preview_makes_exactly_one_level() {
        let art = prepare_preview(fake_media(), raster(1000, 500), 200);
        assert_eq!(art.levels.len(), 1);
        assert_eq!(art.size(), (200, 100));
        // 已经够小就原样一级
        let art = prepare_preview(fake_media(), raster(100, 50), 200);
        assert_eq!(art.size(), (100, 50));
    }

    #[test]
    fn pick_uses_the_long_edges() {
        let art = prepare(fake_media(), raster(400, 300), 100);
        let longs = art.long_edges();
        assert_eq!(lod::pick(&longs, 400), 0);
        // 300 需要 400 那一级（200 不够）
        assert_eq!(lod::pick(&longs, 300), 0);
        assert_eq!(lod::pick(&longs, 200), 1);
        assert_eq!(lod::pick(&longs, 150), 1);
        assert_eq!(lod::pick(&longs, 100), 2);
        assert_eq!(lod::pick(&longs, 10), 2);
    }

    fn fake_media() -> Media {
        Media {
            path: std::path::PathBuf::from("/tmp/x.png"),
            file_size: 1,
            format: mojia_image_core::Format::Png,
            stored: Some((400, 300)),
            orientation: mojia_image_core::D4::IDENTITY,
        }
    }
}
