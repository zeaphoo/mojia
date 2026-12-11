//! 解码：格式探测 + EXIF orientation + **唯一一条归一化出口**。
//!
//! 纪律（`docs/24` §2 D4、§14 R3）：UI 层不许自己调解码器。所有格式最终都变成
//! [`Loaded`]（`Raster` = RGBA8 非预乘 + 已定向），差别只在这里处理一次。
//!
//! V0 的解码主力是 `image`（纯 Rust，能在线程里跑，带 `Limits`）。
//! AVIF/HEIF/SVG 需要 `gdk-pixbuf` / `resvg` 兜底，排在 V5（`docs/24` §4.1）；
//! 现在遇到它们要给**能看懂的错误**，不是 `image` 的 "unsupported format"。

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use crate::geom::D4;
use crate::raster::{Raster, RasterError};

/// 解码上限：超过就明确拒绝，而不是让进程被 OOM 杀掉（`docs/24` §4.2）。
pub const MAX_SIDE: u32 = 65_535;
/// 解码器允许在一次解码里分配的总量上限（`image::Limits::max_alloc`）。
pub const MAX_ALLOC: u64 = 1 << 30; // 1 GiB
/// 探测时读多少字节来认格式（够 SVG 的 XML 头）。
const SNIFF_LEN: usize = 512;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("打不开 {path}：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} 暂不支持（{1}）")]
    Unsupported(Format, &'static str),
    #[error("解不出来：{0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Raster(#[from] RasterError),
    #[error("{0}")]
    Exif(String),
}

/// 认得的格式。**能不能解**与**认不认得**是两件事（`docs/24` §4.1）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    Webp,
    Tiff,
    Bmp,
    Ico,
    Tga,
    Pnm,
    Qoi,
    Hdr,
    OpenExr,
    Dds,
    Farbfeld,
    /// AVIF：V5 走 `gdk-pixbuf`（本机有 `libpixbufloader-avif.so`）。
    Avif,
    /// HEIF/HEIC：同上。
    Heif,
    /// JPEG XL：系统有 `libjxl`，但**没有 gdk-pixbuf loader**，`image` 也不支持。
    Jxl,
    /// SVG：V5 走 `resvg`。
    Svg,
    Unknown,
}

impl Format {
    /// 界面上显示的短名。
    pub const fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Gif => "GIF",
            Format::Webp => "WebP",
            Format::Tiff => "TIFF",
            Format::Bmp => "BMP",
            Format::Ico => "ICO",
            Format::Tga => "TGA",
            Format::Pnm => "PNM",
            Format::Qoi => "QOI",
            Format::Hdr => "HDR",
            Format::OpenExr => "OpenEXR",
            Format::Dds => "DDS",
            Format::Farbfeld => "Farbfeld",
            Format::Avif => "AVIF",
            Format::Heif => "HEIF",
            Format::Jxl => "JPEG XL",
            Format::Svg => "SVG",
            Format::Unknown => "未知格式",
        }
    }

    pub const fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Gif => "image/gif",
            Format::Webp => "image/webp",
            Format::Tiff => "image/tiff",
            Format::Bmp => "image/bmp",
            Format::Ico => "image/x-icon",
            Format::Tga => "image/x-tga",
            Format::Pnm => "image/x-portable-anymap",
            Format::Qoi => "image/qoi",
            Format::Hdr => "image/vnd.radiance",
            Format::OpenExr => "image/x-exr",
            Format::Dds => "image/vnd-ms.dds",
            Format::Farbfeld => "image/x-farbfeld",
            Format::Avif => "image/avif",
            Format::Heif => "image/heif",
            Format::Jxl => "image/jxl",
            Format::Svg => "image/svg+xml",
            Format::Unknown => "application/octet-stream",
        }
    }

    /// V0 能不能解（其余的要等兜底解码器，见模块注释）。
    pub const fn is_decodable(self) -> bool {
        matches!(
            self,
            Format::Png
                | Format::Jpeg
                | Format::Gif
                | Format::Webp
                | Format::Tiff
                | Format::Bmp
                | Format::Ico
                | Format::Tga
                | Format::Pnm
                | Format::Qoi
                | Format::Hdr
                | Format::OpenExr
                | Format::Dds
                | Format::Farbfeld
        )
    }

    /// 后缀（小写）→ 格式。`nav` 用它筛同目录的可看图，`save` 用它推到导出格式。
    pub fn from_extension(ext: &str) -> Option<Self> {
        let ext = ext.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" => Format::Png,
            "jpg" | "jpeg" | "jpe" | "jfif" => Format::Jpeg,
            "gif" => Format::Gif,
            "webp" => Format::Webp,
            "tif" | "tiff" => Format::Tiff,
            "bmp" => Format::Bmp,
            "ico" => Format::Ico,
            "tga" => Format::Tga,
            "pnm" | "ppm" | "pgm" | "pbm" | "pam" => Format::Pnm,
            "qoi" => Format::Qoi,
            "hdr" => Format::Hdr,
            "exr" => Format::OpenExr,
            "dds" => Format::Dds,
            "ff" => Format::Farbfeld,
            "avif" => Format::Avif,
            "heif" | "heic" | "hif" => Format::Heif,
            "jxl" => Format::Jxl,
            "svg" => Format::Svg,
            _ => return None,
        })
    }

    /// `image` 的格式枚举 → 我们的。
    pub fn from_image(format: image::ImageFormat) -> Self {
        match format {
            image::ImageFormat::Png => Format::Png,
            image::ImageFormat::Jpeg => Format::Jpeg,
            image::ImageFormat::Gif => Format::Gif,
            image::ImageFormat::WebP => Format::Webp,
            image::ImageFormat::Tiff => Format::Tiff,
            image::ImageFormat::Bmp => Format::Bmp,
            image::ImageFormat::Ico => Format::Ico,
            image::ImageFormat::Tga => Format::Tga,
            image::ImageFormat::Pnm => Format::Pnm,
            image::ImageFormat::Qoi => Format::Qoi,
            image::ImageFormat::Hdr => Format::Hdr,
            image::ImageFormat::OpenExr => Format::OpenExr,
            image::ImageFormat::Dds => Format::Dds,
            image::ImageFormat::Farbfeld => Format::Farbfeld,
            image::ImageFormat::Avif => Format::Avif,
            _ => Format::Unknown,
        }
    }

    /// 解码不了的格式，给一句人话（V5 会补上兜底路径）。
    const fn why_not(self) -> &'static str {
        match self {
            Format::Avif => "AVIF 解码要等 V5 接 gdk-pixbuf 兜底",
            Format::Heif => "HEIF/HEIC 解码要等 V5 接 gdk-pixbuf 兜底",
            Format::Jxl => "本机没有 JPEG XL 的 gdk-pixbuf loader，`image` 也不支持",
            Format::Svg => "SVG 渲染要等 V5 接 resvg",
            Format::Unknown => "认不出这个格式",
            _ => "",
        }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 文件的元信息（**不**含像素）。`probe` 只读头部，所以可以拿来预加载相邻图。
#[derive(Clone, Debug)]
pub struct Media {
    pub path: PathBuf,
    pub file_size: u64,
    pub format: Format,
    /// 文件里存的像素尺寸（**未**按 orientation 转正时）。解不了的格式为 `None`。
    pub stored: Option<(u32, u32)>,
    /// 需要施加到像素上的变换（EXIF orientation）。
    pub orientation: D4,
}

impl Media {
    /// 显示尺寸（已按 orientation 转正）。
    pub fn display_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.stored?;
        Some(self.orientation.size_of(w, h))
    }

    /// 界面上的一行："4032×3024 · JPEG · 2.4 MB"。
    pub fn summary(&self) -> String {
        let size = match self.display_size() {
            Some((w, h)) => format!("{w}×{h}"),
            None => "尺寸未知".to_string(),
        };
        format!(
            "{size} · {} · {}",
            self.format.label(),
            human_size(self.file_size)
        )
    }
}

/// 解好的图：`raster` 已经按 orientation 转正（调用方不必再管 EXIF）。
#[derive(Clone, Debug)]
pub struct Loaded {
    pub media: Media,
    pub raster: Raster,
}

/// 只读头部：格式、尺寸、EXIF 朝向。**不做解码**，用来快速铺标题栏/预加载。
pub fn probe(path: &Path) -> Result<Media, DecodeError> {
    let file_size = std::fs::metadata(path)
        .map_err(|source| DecodeError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .len();

    let head = read_head(path)?;
    let orientation = exif_orientation(path).unwrap_or(D4::IDENTITY);

    // 先认"认得但解不了"的：给能看懂的错误，而不是把 `image` 的返回原样透出。
    if let Some(format) = sniff_undecodable(&head) {
        return Ok(Media {
            path: path.to_path_buf(),
            file_size,
            format,
            stored: None,
            orientation,
        });
    }

    let reader = open_reader(path)?;
    let format = reader
        .format()
        .map(Format::from_image)
        .unwrap_or(Format::Unknown);
    let stored = if format.is_decodable() {
        // 只读头部，不解像素（PNG/JPEG/TIFF 都在头部写宽度）
        reader.into_dimensions().ok()
    } else {
        None
    };
    Ok(Media {
        path: path.to_path_buf(),
        file_size,
        format,
        stored,
        orientation,
    })
}

/// 从内存里的图片字节解码（导出后自检/将来"粘贴图片"用）。
///
/// 与 [`load`] 走同一条归一化出口（同样的 `Limits`、同样返回 `Raster`）。
pub fn load_from_bytes(bytes: &[u8]) -> Result<Raster, DecodeError> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|source| DecodeError::Io {
            path: PathBuf::from("<memory>"),
            source,
        })?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let decoded = reader.decode()?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Raster::new(width, height, rgba.into_raw()).map_err(DecodeError::Raster)
}

/// 解码并归一化。**这是唯一的解码入口**（V0 走 `image`）。
pub fn load(path: &Path) -> Result<Loaded, DecodeError> {
    let started = std::time::Instant::now();
    let media = probe(path)?;
    if !media.format.is_decodable() {
        return Err(DecodeError::Unsupported(
            media.format,
            media.format.why_not(),
        ));
    }
    let mut reader = open_reader(path)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let decoded = reader.decode()?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    tracing::debug!(
        path = %path.display(),
        width,
        height,
        orientation = ?media.orientation,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "解码完成"
    );
    let raster = Raster::new(width, height, rgba.into_raw())?.oriented(media.orientation);
    Ok(Loaded { media, raster })
}

fn open_reader(path: &Path) -> Result<image::ImageReader<BufReader<File>>, DecodeError> {
    let file = File::open(path).map_err(|source| DecodeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|source| DecodeError::Io {
            path: path.to_path_buf(),
            source,
        })
}

fn read_head(path: &Path) -> Result<Vec<u8>, DecodeError> {
    let mut file = File::open(path).map_err(|source| DecodeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut head = vec![0u8; SNIFF_LEN];
    let mut filled = 0;
    while filled < SNIFF_LEN {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(source) => {
                return Err(DecodeError::Io {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }
    head.truncate(filled);
    Ok(head)
}

/// 按 magic 认"`image` 解不了"的格式。
///
/// 只看字节，不看后缀 —— 后缀是可以随便改的，而"打开一张 .png 其实是 AVIF" 恰恰是
/// 用户最先撞上的情况。
fn sniff_undecodable(head: &[u8]) -> Option<Format> {
    // ISO-BMFF：偏移 4 是 "ftyp"，8 起是 brand
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = &head[8..12];
        return Some(match brand {
            b"avif" | b"avis" => Format::Avif,
            b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"hevm" | b"hevs"
            | b"mif1" | b"msf1" => Format::Heif,
            _ => return None,
        });
    }
    // JPEG XL：裸码流 FF 0A，容器 "JXL "（偏移 4）
    if head.starts_with(&[0xff, 0x0a]) || (head.len() >= 8 && &head[4..8] == b"JXL ") {
        return Some(Format::Jxl);
    }
    // SVG：跳过多余空白，看是不是 XML/SVG
    let text = head
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &head[i..])?;
    if text.starts_with(b"<?xml") || text.starts_with(b"<svg") || text.starts_with(b"<!DOCTYPE svg")
    {
        return Some(Format::Svg);
    }
    None
}

/// 读 EXIF 的 `Orientation`（1..=8）。读不到就按"原样"处理，不报错 ——
/// 元数据坏了不该让看图软件把图转歪。
fn exif_orientation(path: &Path) -> Option<D4> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let value = field.value.get_uint(0)?;
    Some(D4::from_exif(value as u16))
}

/// "2.4 MB" / "812 KB" / "37 B"。
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mojia-image-core-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    /// 一张 6×4 的真 PNG（用 `image` 编码），用来验 probe/load 的闭环。
    fn write_png(path: &Path, width: u32, height: u32) -> Raster {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[(x * 40) as u8, (y * 60) as u8, 7, 255]);
            }
        }
        let raster = Raster::new(width, height, pixels).expect("构造");
        let bytes = crate::save::encode(&raster, crate::save::ExportFormat::Png, 90).expect("编码");
        std::fs::write(path, bytes).expect("写文件");
        raster
    }

    #[test]
    fn probe_and_load_roundtrip() {
        let dir = tmpdir();
        let path = dir.join("roundtrip.png");
        let src = write_png(&path, 6, 4);

        let media = probe(&path).expect("probe");
        assert_eq!(media.format, Format::Png);
        assert_eq!(media.stored, Some((6, 4)));
        assert_eq!(media.display_size(), Some((6, 4)));
        assert_eq!(media.orientation, D4::IDENTITY);
        assert!(media.file_size > 0);

        let loaded = load(&path).expect("load");
        assert_eq!((loaded.raster.width, loaded.raster.height), (6, 4));
        assert_eq!(loaded.raster.pixels, src.pixels);

        std::fs::remove_file(&path).ok();
    }

    /// 后缀骗人也能认对：`.png` 里其实是 JPEG。
    #[test]
    fn probe_uses_magic_not_extension() {
        let dir = tmpdir();
        let path = dir.join("actually-jpeg.png");
        let raster = Raster::new(2, 2, vec![0x40; 16]).expect("构造");
        let bytes =
            crate::save::encode(&raster, crate::save::ExportFormat::Jpeg, 90).expect("编码");
        std::fs::write(&path, bytes).expect("写");

        let media = probe(&path).expect("probe");
        assert_eq!(media.format, Format::Jpeg);
        std::fs::remove_file(&path).ok();
    }

    /// AVIF/HEIF/JXL 要给出"认得但不支持"，而不是"未知格式"。
    #[test]
    fn sniffs_formats_image_cannot_decode() {
        let mut avif = vec![0, 0, 0, 0x20];
        avif.extend_from_slice(b"ftypavif");
        avif.extend_from_slice(&[0; 8]);
        assert_eq!(sniff_undecodable(&avif), Some(Format::Avif));

        let mut heic = vec![0, 0, 0, 0x18];
        heic.extend_from_slice(b"ftypheic");
        assert_eq!(sniff_undecodable(&heic), Some(Format::Heif));

        assert_eq!(
            sniff_undecodable(&[0xff, 0x0a, 0x00, 0x00]),
            Some(Format::Jxl)
        );
        assert_eq!(
            sniff_undecodable(b"  \n<?xml version=\"1.0\"?><svg/>"),
            Some(Format::Svg)
        );
        // 正常 PNG 不该被误判
        assert_eq!(
            sniff_undecodable(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
            None
        );
        // 空文件
        assert_eq!(sniff_undecodable(&[]), None);
    }

    #[test]
    fn unsupported_format_has_a_readable_error() {
        let err = DecodeError::Unsupported(Format::Avif, Format::Avif.why_not());
        let text = err.to_string();
        assert!(text.contains("AVIF"), "{text}");
        assert!(text.contains("gdk-pixbuf"), "{text}");
    }

    #[test]
    fn missing_file_is_io_error_not_panic() {
        let err = probe(Path::new("/nonexistent/mojia/nope.png")).unwrap_err();
        assert!(matches!(err, DecodeError::Io { .. }), "{err:?}");
    }

    #[test]
    fn format_from_extension_covers_the_usual_suspects() {
        assert_eq!(Format::from_extension("JPG"), Some(Format::Jpeg));
        assert_eq!(Format::from_extension("png"), Some(Format::Png));
        assert_eq!(Format::from_extension("txt"), None);
        assert!(!Format::Avif.is_decodable());
        assert!(Format::Png.is_decodable());
    }

    #[test]
    fn human_size_reads_like_a_file_manager() {
        assert_eq!(human_size(37), "37 B");
        assert_eq!(human_size(2048), "2 KB");
        assert_eq!(human_size(2 * 1024 * 1024 + 400_000), "2.4 MB");
    }
}
