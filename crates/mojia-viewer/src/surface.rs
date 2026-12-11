//! `Raster` → `GdkTexture`：剪贴板与胶片条缩略图用。
//!
//! 与 cairo 的分工（实测见 `docs/24` §18.2 ④）：
//!
//! | 去向 | 需要的布局 | 谁负责 |
//! |---|---|---|
//! | cairo 绘图 | ARGB32 **预乘**（小端 BGRA） | [`crate::artwork`]（worker 里转） |
//! | `GdkTexture` | `R8g8b8a8` **非预乘** | 这里（直接借字节，零拷贝） |
//!
//! 实测补充：`GdkTexture::download()` 与 `download_bytes()` 默认都给 ARGB32 预乘，
//! 要拿回非预乘 RGBA 必须 `TextureDownloader::set_format(R8g8b8a8)`。

use gtk::gdk;
use gtk::glib;

#[cfg(test)]
use gtk::prelude::*;
use mojia_image_core::Raster;

/// `Raster` → `GdkTexture`（零拷贝：`Bytes` 直接引用这块像素）。
pub fn to_texture(raster: &Raster) -> Option<gdk::MemoryTexture> {
    let bytes = glib::Bytes::from(&raster.pixels);
    Some(gdk::MemoryTexture::new(
        raster.width as i32,
        raster.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        raster.width as usize * 4,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_downloads_back_unchanged() {
        let pixels = vec![
            0x11, 0x22, 0x33, 0xff, // 不透明
            0xff, 0x80, 0x00, 0x80, // 半透明
        ];
        let raster = Raster::new(2, 1, pixels.clone()).expect("构造");
        let texture = to_texture(&raster).expect("建 texture");
        assert_eq!((texture.width(), texture.height()), (2, 1));

        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        assert_eq!(stride, 8);
        assert_eq!(&bytes.as_ref()[0..8], pixels.as_slice());
    }
}
