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
    /// 位图的物理尺寸（逻辑像素）。夹指针位置时按它留余量，让光标整只可见。
    pub size: (i32, i32),
}

pub fn load_cursor(scale: i32) -> LoadedCursor {
    let requested = std::env::var("XCURSOR_THEME").ok();
    let nominal = std::env::var("XCURSOR_SIZE")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(24)
        * scale.max(1) as u32;

    // **候选主题列表，不是只试一个**。
    //
    // `/usr/share/icons/default` 通常**只有 index.theme**（里面写
    // `Inherits=DMZ-White`），并没有 cursors 目录；更常见的真实主题叫 `Adwaita`。
    // 以前只试 `$XCURSOR_THEME`（默认 "default"），于是必然失败、退回内置箭头——
    // 而内置箭头是个 64x64 的大画布，画出来的形状/大小都不对（用户：
    // "光标到处都是一团糟"）。这里按顺序试，直到某个主题能给出 `default` 光标。
    let mut candidates: Vec<String> = Vec::new();
    if let Some(name) = requested.clone() {
        candidates.push(name);
    }
    for name in ["Adwaita", "DMZ-White", "hicolor"] {
        candidates.push(name.to_string());
    }

    for name in &candidates {
        match load_from_theme(name, nominal) {
            Ok(cursor) => {
                debug!(theme = %name, "光标主题已加载");
                return cursor;
            }
            Err(err) => debug!(theme = %name, %err, "这个光标主题不可用"),
        }
    }

    warn!("所有光标主题都不可用，使用内置箭头");
    // 内置数据是 64x64 的原始 RGBA（内容在左上 32x32）：只上传有内容的那块，
    // 免得画布比箭头大一圈、热点和尺寸都不对
    const SIZE: i32 = 32;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        let start = (y * 64 * 4) as usize;
        let end = start + (SIZE * 4) as usize;
        pixels.extend_from_slice(&FALLBACK_CURSOR_DATA[start..end]);
    }
    LoadedCursor {
        hotspot: Point::from((1, 1)),
        size: (SIZE, SIZE),
        buffer: MemoryRenderBuffer::from_slice(
            &pixels,
            Fourcc::Argb8888,
            (SIZE, SIZE),
            scale.max(1),
            Transform::Normal,
            None,
        ),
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
        size: (image.width as i32, image.height as i32),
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
