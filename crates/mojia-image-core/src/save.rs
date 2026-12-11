//! 导出：**决策**（存哪、什么格式、什么质量）与**原子写**。
//!
//! ## 三条不可退让的规矩（`docs/24` §10）
//!
//! 1. **默认另存副本，不覆盖原图**。看图软件把用户的照片改坏了是最坏的失败，
//!    比"多一个文件"坏得多；
//! 2. **冲突自动加序号**，不弹窗打断（`a-annotated.jpg` 已有 → `a-annotated-2.jpg`）；
//! 3. **原子写**：先写 `.part` 再 `rename`，任何失败都不留下半张图。
//!
//! 决策部分是纯函数（`plan_with` + `exists` 注入），所以不用碰真文件系统就能测。

use std::io::Write;
use std::path::{Path, PathBuf};

use image::ImageEncoder;

use crate::decode::Format;
use crate::raster::Raster;

/// 另存副本的后缀。中文环境用中文，与界面语言一致。
pub const DEFAULT_SUFFIX: &str = "-标注";
/// JPEG 默认质量：90 是"看不出差别"与"体积可接受"的常见平衡点。
pub const DEFAULT_JPEG_QUALITY: u8 = 90;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExportFormat {
    Png,
    Jpeg,
    Webp,
}

impl ExportFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            ExportFormat::Png => "png",
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Webp => "webp",
        }
    }

    /// 有损格式（改质量有意义）。
    pub const fn is_lossy(self) -> bool {
        matches!(self, ExportFormat::Jpeg)
    }

    /// 默认导出格式：源是 JPEG 就继续 JPEG（体积与习惯），其余一律 PNG（无损、保透明）。
    pub const fn from_source(format: Format) -> Self {
        match format {
            Format::Jpeg => ExportFormat::Jpeg,
            _ => ExportFormat::Png,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ExportFormat::Png => "PNG",
            ExportFormat::Jpeg => "JPEG",
            ExportFormat::Webp => "WebP（无损）",
        }
    }
}

/// 一次导出的决定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub target: PathBuf,
    pub format: ExportFormat,
    pub quality: u8,
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("{path} 写入失败：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("编码失败：{0}")]
    Encode(#[from] image::ImageError),
    #[error("像素数据不完整：{0}")]
    Raster(#[from] crate::raster::RasterError),
}

/// 真文件系统版：`plan_with` + `Path::exists`。
pub fn plan_for(source: &Path, source_format: Format, suffix: &str) -> Plan {
    plan_with(source, source_format, suffix, DEFAULT_JPEG_QUALITY, |p| {
        p.exists()
    })
}

/// 纯逻辑版：`exists` 由调用方注入（单测用假的，真跑用 `Path::exists`）。
pub fn plan_with(
    source: &Path,
    source_format: Format,
    suffix: &str,
    quality: u8,
    exists: impl Fn(&Path) -> bool,
) -> Plan {
    let format = ExportFormat::from_source(source_format);
    let target = unique_path(source, suffix, format.extension(), &exists);
    Plan {
        target,
        format,
        quality: quality.clamp(1, 100),
    }
}

/// `<名><suffix>.<ext>`，已存在就 `<名><suffix>-2.<ext>`、`-3` …
pub fn unique_path(
    source: &Path,
    suffix: &str,
    extension: &str,
    exists: &impl Fn(&Path) -> bool,
) -> PathBuf {
    let dir = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let base = format!("{stem}{suffix}");
    let mut candidate = dir.join(format!("{base}.{extension}"));
    let mut n = 2;
    while exists(&candidate) {
        candidate = dir.join(format!("{base}-{n}.{extension}"));
        n += 1;
    }
    candidate
}

/// 编码到内存（导出、复制到剪贴板、单测都要用）。
pub fn encode(raster: &Raster, format: ExportFormat, quality: u8) -> Result<Vec<u8>, SaveError> {
    let (w, h) = (raster.width, raster.height);
    let rgba = image::RgbaImage::from_raw(w, h, raster.pixels.clone()).ok_or_else(|| {
        SaveError::Raster(crate::raster::RasterError::BadLength(
            raster.pixels.len(),
            w,
            h,
            w as usize * h as usize * 4,
        ))
    })?;
    let mut out = Vec::new();
    match format {
        ExportFormat::Png => {
            image::DynamicImage::ImageRgba8(rgba)
                .write_to(std::io::Cursor::new(&mut out), image::ImageFormat::Png)?;
        }
        ExportFormat::Jpeg => {
            // JPEG 没有 alpha：拍平到白底（黑底会让透明 PNG 变成一片黑）
            let rgb = flatten_on_white(&rgba);
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                std::io::Cursor::new(&mut out),
                quality.clamp(1, 100),
            );
            encoder.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)?;
        }
        ExportFormat::Webp => {
            image::codecs::webp::WebPEncoder::new_lossless(std::io::Cursor::new(&mut out)).encode(
                &raster.pixels,
                w,
                h,
                image::ExtendedColorType::Rgba8,
            )?;
        }
    }
    Ok(out)
}

/// 编码 + 原子写到 `plan.target`。
pub fn save(raster: &Raster, plan: &Plan) -> Result<PathBuf, SaveError> {
    let bytes = encode(raster, plan.format, plan.quality)?;
    write_atomic(&plan.target, &bytes)?;
    Ok(plan.target.clone())
}

/// 原子写：`<目标>.part` → `fsync` → `rename`。
///
/// 同目录 rename 是原子的（POSIX），所以读者要么看到旧内容、要么看到完整的新内容，
/// 不会看到半张图。失败路径删掉 `.part`，不留垃圾。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    let io_err = |p: &Path| {
        let p = p.to_path_buf();
        move |source| SaveError::Io {
            path: p.clone(),
            source,
        }
    };
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    match result {
        Ok(()) => Ok(()),
        Err(source) => {
            std::fs::remove_file(&tmp).ok();
            Err(io_err(path)(source))
        }
    }
}

fn flatten_on_white(rgba: &image::RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 4 * 3);
    for pixel in rgba.pixels() {
        let [r, g, b, a] = pixel.0;
        let a = u16::from(a);
        let blend = |c: u8| -> u8 {
            // 预乘到白底：c*a + 255*(255-a)，除以 255
            (((u16::from(c) * a) + 255 * (255 - a)) / 255).min(255) as u8
        };
        out.extend_from_slice(&[blend(r), blend(g), blend(b)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn sample(w: u32, h: u32) -> Raster {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[(x * 20) as u8, (y * 20) as u8, 128, 255]);
            }
        }
        Raster::new(w, h, pixels).expect("构造")
    }

    /// 默认不覆盖原图：目标名带后缀。
    #[test]
    fn plan_never_targets_the_source() {
        let plan = plan_with(
            Path::new("/photos/IMG_0001.jpg"),
            Format::Jpeg,
            DEFAULT_SUFFIX,
            DEFAULT_JPEG_QUALITY,
            |_| false,
        );
        assert_eq!(plan.target, Path::new("/photos/IMG_0001-标注.jpg"));
        assert_eq!(plan.format, ExportFormat::Jpeg);
        assert_ne!(plan.target, Path::new("/photos/IMG_0001.jpg"));
    }

    /// 冲突自动加序号，连着三张都不撞名。
    #[test]
    fn collisions_get_sequence_numbers() {
        let mut taken: HashSet<PathBuf> = HashSet::new();
        taken.insert(PathBuf::from("/p/a-标注.png"));
        taken.insert(PathBuf::from("/p/a-标注-2.png"));
        let plan = plan_with(
            Path::new("/p/a.png"),
            Format::Png,
            DEFAULT_SUFFIX,
            90,
            |p| taken.contains(p),
        );
        assert_eq!(plan.target, Path::new("/p/a-标注-3.png"));
    }

    /// 源格式决定默认导出格式：PNG 保透明，JPEG 继续 JPEG。
    #[test]
    fn format_follows_source() {
        assert_eq!(ExportFormat::from_source(Format::Jpeg), ExportFormat::Jpeg);
        assert_eq!(ExportFormat::from_source(Format::Png), ExportFormat::Png);
        assert_eq!(ExportFormat::from_source(Format::Gif), ExportFormat::Png);
        assert_eq!(
            ExportFormat::from_source(Format::Unknown),
            ExportFormat::Png
        );
    }

    /// PNG 编码 → 解码 → 像素完全一致（无损），alpha 也保住。
    #[test]
    fn png_roundtrip_is_lossless() {
        let mut raster = sample(4, 3);
        raster.pixels[3] = 0x40; // 左上角半透明
        let bytes = encode(&raster, ExportFormat::Png, 90).expect("编码");
        let back = image::load_from_memory(&bytes).expect("解码").into_rgba8();
        assert_eq!(back.dimensions(), (4, 3));
        assert_eq!(back.into_raw(), raster.pixels);
    }

    /// JPEG 没有 alpha：透明像素必须落到白底，不能变黑。
    #[test]
    fn jpeg_flattens_alpha_onto_white() {
        let raster = Raster::new(1, 1, vec![0, 0, 0, 0]).expect("构造");
        let bytes = encode(&raster, ExportFormat::Jpeg, 95).expect("编码");
        let back = image::load_from_memory(&bytes).expect("解码").into_rgb8();
        let [r, g, b] = back.get_pixel(0, 0).0;
        assert!(
            r > 200 && g > 200 && b > 200,
            "应该是白的，实际 {r},{g},{b}"
        );
    }

    #[test]
    fn webp_roundtrip_keeps_size() {
        let raster = sample(3, 2);
        let bytes = encode(&raster, ExportFormat::Webp, 90).expect("编码");
        let back = image::load_from_memory(&bytes).expect("解码");
        assert_eq!((back.width(), back.height()), (3, 2));
    }

    /// 原子写：内容正确，且不留下 `.part`。
    #[test]
    fn write_atomic_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("mojia-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建目录");
        let target = dir.join("out.png");
        write_atomic(&target, b"hello").expect("写");
        assert_eq!(std::fs::read(&target).expect("读"), b"hello");
        assert!(!dir.join("out.png.part").exists(), "不该留下 .part");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 写失败（目标是目录）也要清理 `.part`，且错误里带路径。
    #[test]
    fn failed_write_cleans_part_file() {
        let dir = std::env::temp_dir().join(format!("mojia-save-fail-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("target.png")).expect("建目录");
        let target = dir.join("target.png");
        let err = write_atomic(&target, b"x").unwrap_err();
        assert!(err.to_string().contains("target.png"), "{err}");
        assert!(!dir.join("target.png.part").exists(), "不该留下 .part");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn quality_is_clamped() {
        let plan = plan_with(Path::new("/p/a.png"), Format::Png, "-x", 255, |_| false);
        assert_eq!(plan.quality, 100);
        let plan = plan_with(Path::new("/p/a.png"), Format::Png, "-x", 0, |_| false);
        assert_eq!(plan.quality, 1);
    }
}
