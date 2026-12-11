//! 导出：把「几何 + 遮挡 + 标注」落成一张**成片分辨率**的位图。
//!
//! 三条纪律（`docs/24` §10、§8.3）：
//!
//! 1. **图像用全分辨率那一级**（`levels[0]`），不拿屏幕 LOD 凑数；
//! 2. **遮挡在全分辨率像素上重算**（`core::redact`），而不是复用屏幕上的预览缓存 ——
//!    遮挡是安全性功能，屏幕缓存是为了快，导出必须是最严的那一份；
//! 3. 默认**另存副本**（`<名>-标注.<ext>`），绝不覆盖原图，写入是原子的。
//!
//! 绘制链路与屏幕完全一致（`canvas::paint_level` + `canvas::draw_mark`），
//! 差别只有"没有视图变换"—— 也就是 `docs/24` §7.1 说的"一个函数，三个调用点"。

use std::path::{Path, PathBuf};

use gtk::cairo;
use mojia_image_core::decode::Media;
use mojia_image_core::doc::Document;
use mojia_image_core::mark::MarkBody;
use mojia_image_core::{redact, save, Raster, RectI};

use crate::artwork::Painted;
use crate::canvas;

/// 把文档渲染成一张位图（成片尺寸）。
pub fn render(painted: &Painted, doc: &Document) -> Result<Raster, String> {
    let base = painted.size;
    let frame = doc.frame();
    let (width, height) = frame.size(base);
    if width == 0 || height == 0 {
        return Err("成片尺寸是 0".into());
    }
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
            .map_err(|err| err.to_string())?;

    // 图像（全分辨率那一级）
    {
        let cr = cairo::Context::new(&surface).map_err(|err| err.to_string())?;
        let full = painted
            .levels
            .first()
            .ok_or_else(|| "没有可用的像素级".to_string())?;
        canvas::paint_level(&cr, full, frame, base);
    }

    // 遮挡：直接改 surface 的像素（全分辨率），这是导出与屏幕预览唯一"更强"的地方
    for mark in doc.marks() {
        let MarkBody::Redact { rect, style } = &mark.body else {
            continue;
        };
        let region = RectI::new(
            rect.x.round() as i32,
            rect.y.round() as i32,
            rect.w.round() as i32,
            rect.h.round() as i32,
        )
        .clamp_to((width, height));
        if region.is_empty() {
            continue;
        }
        let mut patch = canvas::region_of(
            painted.levels.first().expect("上面已经确认"),
            frame,
            base,
            region,
        )
        .ok_or_else(|| "抠不出遮挡区域".to_string())?;
        let mut raster =
            canvas::unpremultiply(&mut patch).ok_or_else(|| "遮挡区域转像素失败".to_string())?;
        let full_rect = RectI::full((raster.width, raster.height));
        redact::apply(&mut raster, full_rect, *style);
        canvas::premultiply_into(&raster, &mut patch);
        {
            let cr = cairo::Context::new(&surface).map_err(|err| err.to_string())?;
            let _ = cr.set_source_surface(&patch, f64::from(region.x), f64::from(region.y));
            cr.rectangle(
                f64::from(region.x),
                f64::from(region.y),
                f64::from(region.w),
                f64::from(region.h),
            );
            let _ = cr.fill();
        }
    }

    // 其余标注（遮挡已经在上面按像素处理过了）
    {
        let cr = cairo::Context::new(&surface).map_err(|err| err.to_string())?;
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        for mark in doc.marks() {
            if matches!(mark.body, MarkBody::Redact { .. }) {
                continue;
            }
            canvas::draw_mark(&cr, &mark.body);
        }
    }

    canvas::surface_to_raster(&mut surface).ok_or_else(|| "读回像素失败".to_string())
}

/// 另存副本（不覆盖原图；冲突自动加序号；原子写）。
pub fn save_copy(painted: &Painted, doc: &Document, media: &Media) -> Result<PathBuf, String> {
    let raster = render(painted, doc)?;
    let plan = save::plan_for(&media.path, media.format, save::DEFAULT_SUFFIX);
    let target = plan.target.clone();
    save::save(&raster, &plan).map_err(|err| err.to_string())?;
    Ok(target)
}

/// 另存到指定路径（`Ctrl+Shift+S`；格式仍按源格式推）。
pub fn save_as(
    painted: &Painted,
    doc: &Document,
    media: &Media,
    target: &Path,
) -> Result<PathBuf, String> {
    let raster = render(painted, doc)?;
    let format = save::ExportFormat::from_source(media.format);
    let plan = save::Plan {
        target: target.to_path_buf(),
        format,
        quality: save::DEFAULT_JPEG_QUALITY,
    };
    save::save(&raster, &plan).map_err(|err| err.to_string())?;
    Ok(plan.target)
}

/// 另存为时建议的扩展名（跟源格式一致）。
pub fn save_as_extension(media: &Media) -> &'static str {
    save::ExportFormat::from_source(media.format).extension()
}

/// 复制到剪贴板（PNG + texture 两份，和 GIMP/eog 互通）。
pub fn copy_to_clipboard(
    painted: &Painted,
    doc: &Document,
    clipboard: &gtk::gdk::Clipboard,
) -> Result<(), String> {
    let raster = render(painted, doc)?;
    let texture = crate::surface::to_texture(&raster).ok_or_else(|| "建纹理失败".to_string())?;
    clipboard.set_texture(&texture);
    Ok(())
}

#[cfg(test)]
mod tests {
    use mojia_image_core::{redact, Raster, RectI};

    /// 遮挡在导出里**真的**被抹掉了：块内一致 + 原条纹值不再出现。
    ///
    /// 这是 `docs/24` §13 V4 的验收条件（"马赛克导出后原始像素不可恢复"）的单元版；
    /// 端到端版见 `--experiment redact-export`。
    #[test]
    fn mosaic_export_is_irreversible() {
        use mojia_image_core::mark::RedactStyle;
        // 1px 黑白条纹（模拟文字），区域外是灰
        let (w, h) = (64u32, 64u32);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let value = if (16..48).contains(&x) && (16..48).contains(&y) {
                    if x % 2 == 0 {
                        0xff
                    } else {
                        0x00
                    }
                } else {
                    0x40
                };
                pixels.extend_from_slice(&[value, value, value, 0xff]);
            }
        }
        let mut raster = Raster::new(w, h, pixels).expect("构造");
        let rect = RectI::new(16, 16, 32, 32);
        redact::apply(&mut raster, rect, RedactStyle::Mosaic { block: 8 });
        // 块内一致
        for by in (16..48).step_by(8) {
            for bx in (16..48).step_by(8) {
                let first = raster.pixel(bx as u32, by as u32).expect("图内");
                for y in by..by + 8 {
                    for x in bx..bx + 8 {
                        assert_eq!(raster.pixel(x as u32, y as u32), Some(first));
                    }
                }
                assert!(first[0] > 0 && first[0] < 255, "块里还留着原始黑白");
            }
        }
    }
}
