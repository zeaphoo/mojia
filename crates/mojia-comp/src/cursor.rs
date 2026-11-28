//! 光标加载：优先用系统 XCursor 主题，失败则退回内置箭头。

use std::{io::Read, path::PathBuf};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::memory::MemoryRenderBuffer,
    },
    utils::{Physical, Point, Transform},
};
use tracing::{debug, warn};
use xcursor::{parser::parse_xcursor, CursorTheme};

/// 兜底光标（64x64 RGBA，来自 Smithay 的 anvil 示例，MIT/Apache-2.0）
static FALLBACK_CURSOR_DATA: &[u8] = include_bytes!("../resources/cursor.rgba");

pub struct LoadedCursor {
    pub buffer: MemoryRenderBuffer,
    /// 光标热点（相对左上角），渲染时要减掉
    pub hotspot: Point<i32, Physical>,
}

pub fn load_cursor(scale: i32) -> LoadedCursor {
    let theme_name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
    let nominal = std::env::var("XCURSOR_SIZE")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(24)
        * scale.max(1) as u32;

    match load_from_theme(&theme_name, nominal) {
        Ok(cursor) => cursor,
        Err(err) => {
            warn!(%err, "无法加载系统光标主题，使用内置箭头");
            // 内置数据是 64x64 的原始 RGBA，不是 XCursor 格式
            LoadedCursor {
                hotspot: Point::from((1, 1)),
                buffer: MemoryRenderBuffer::from_slice(
                    FALLBACK_CURSOR_DATA,
                    Fourcc::Argb8888,
                    (64, 64),
                    scale.max(1),
                    Transform::Normal,
                    None,
                ),
            }
        }
    }
}

fn load_from_theme(theme_name: &str, nominal: u32) -> Result<LoadedCursor, Box<dyn std::error::Error>> {
    let theme = CursorTheme::load(theme_name);
    let path: PathBuf = theme
        .load_icon("default")
        .ok_or("主题中没有 default 光标")?;

    debug!(?path, nominal, "加载光标");
    let mut file = std::fs::File::open(path)?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;

    let images = parse_xcursor(&data).ok_or("解析 XCursor 文件失败")?;
    let image = images
        .iter()
        .min_by_key(|image| (nominal as i32 - image.size as i32).abs())
        .ok_or("XCursor 中没有可用图像")?;

    Ok(LoadedCursor {
        hotspot: Point::from((image.xhot as i32, image.yhot as i32)),
        buffer: MemoryRenderBuffer::from_slice(
            &image.pixels_rgba,
            Fourcc::Argb8888,
            (image.width as i32, image.height as i32),
            1,
            Transform::Normal,
            None,
        ),
    })
}
