//! 探针（第二步）：把 DRM 后端要用的渲染链路跑通——**GBM + EGL + 扫描缓冲**。
//!
//! 和 `egl-probe` 的区别：那个走 `EGLDevice`（EGL 自己枚举 GPU），
//! 这个是 DRM 后端的真实路径：
//!
//! ```text
//! /dev/dri/card1 ──▶ GbmDevice ──▶ gbm_surface ──▶ EGLSurface(window)
//!                        │                              │
//!                        │                        GlesRenderer 渲染
//!                        │                              ▼
//!                        │                        eglSwapBuffers
//!                        ▼                              ▼
//!                   EGLDisplay(GBM)        gbm_surface_lock_front_buffer
//!                                                   ▼
//!                                            dmabuf ──▶ KMS 页翻转
//! ```
//!
//! **不拿 DRM master、不设模式、不换 VT**：`gbm::Device` 只要求 fd 可读写；
//! 渲染的是自己的 back buffer，没上屏；跑完就退出，正在用的桌面毫无感觉。
//!
//! 跑法：`cargo run -p mojia-comp --example drm-probe [-- /dev/dri/card1]`

use std::sync::Arc;

use smithay::{
    backend::{
        allocator::{
            dmabuf::{AsDmabuf, DmabufAllocator},
            gbm::{GbmAllocator, GbmBuffer, GbmBufferFlags, GbmDevice},
            Allocator, Buffer, Fourcc, Modifier,
        },
        egl::{
            context::{GlAttributes, PixelFormatRequirements},
            display::{EGLDisplayHandle, PixelFormat},
            ffi, native::EGLNativeSurface, EGLError, EGLContext, EGLDisplay, EGLSurface,
        },
        renderer::{gles::GlesRenderer, Bind, Color32F, Frame, ImportDma, Renderer},
    },
    reexports::gbm::{self, AsRaw},
    utils::{Physical, Rectangle, Size, Transform},
};

/// 把 `gbm::Surface` 包成 EGL 能用的原生窗口表面。
///
/// smithay 0.7 只实现了 Xlib / Wayland 两种 `EGLNativeSurface`，**没有 gbm 的**；
/// 而 NVIDIA 上这条路是唯一可行的（见 docs/22 §33），所以这 20 行 unsafe 就是原型：
/// `eglCreatePlatformWindowSurfaceEXT(display, config, gbm_surface, NULL)`，
/// 失败时退到经典的 `eglCreateWindowSurface`。
struct GbmEglSurface {
    surface: Arc<gbm::Surface<()>>,
}

unsafe impl EGLNativeSurface for GbmEglSurface {
    unsafe fn create(
        &self,
        display: &Arc<EGLDisplayHandle>,
        config_id: ffi::egl::types::EGLConfig,
    ) -> Result<*const std::ffi::c_void, EGLError> {
        let mut surface = unsafe {
            ffi::egl::CreatePlatformWindowSurfaceEXT(
                display.handle,
                config_id,
                self.surface.as_raw() as *mut std::ffi::c_void,
                std::ptr::null(),
            )
        };
        if surface.is_null() {
            let err = unsafe { ffi::egl::GetError() };
            eprintln!("    △ CreatePlatformWindowSurfaceEXT 失败（EGL 错误 0x{err:x}），试 CreateWindowSurface");
            surface = unsafe {
                ffi::egl::CreateWindowSurface(
                    display.handle,
                    config_id,
                    self.surface.as_raw() as *mut std::ffi::c_void,
                    std::ptr::null(),
                )
            };
        }
        if surface.is_null() {
            let err = unsafe { ffi::egl::GetError() };
            eprintln!("    △ CreateWindowSurface 也失败（EGL 错误 0x{err:x}）");
            return Err(EGLError::BadSurface);
        }
        Ok(surface)
    }
}

fn main() {
    println!("== DRM 渲染链路探针（不拿 master、不设模式）==\n");

    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/dri/card1".to_string());

    // ---- 1) gbm_surface + EGL window surface（正解）----
    // 先说结论：这条路在本机（NVIDIA 580）跑通了，DRM 后端就按它写。
    println!("-- 1) gbm_surface → EGL window surface → dmabuf --");
    match gbm_surface_probe(&path) {
        Ok((width, height, fourcc, modifier, planes)) => {
            println!(
                "  ✓ 整条链路成功：锁定的前缓冲 {width}x{height} · 格式 {fourcc:?} · 修饰符 {modifier:?} · {planes} 个平面"
            );
            println!("    渲染目标是驱动自己给的 back buffer（真 GL 表面），不经过 EGLImage");
        }
        Err(err) => println!("  ✗ 失败：{err}"),
    }

    // ---- 2) 对照：smithay 的 Bind<Dmabuf> 为什么不能用 ----
    println!("\n-- 2) 对照：smithay 的 Bind<Dmabuf>（EGLImage renderbuffer）--");
    let usable = bind_dmabuf_matrix(&path);
    if usable == 0 {
        println!("  → 9 个组合全失败：这条路在本机不可用，DRM 后端别用 Bind<Dmabuf>。");
    } else {
        println!("  → {usable} 个组合可用：也可以直接渲染到 dmabuf。");
    }

    // ---- 3) 结论 ----
    println!("\n== 结论（NVIDIA 专有驱动）==");
    println!("  ✓ 渲染路径：gbm_surface + EGL window surface → swap → lock_front_buffer");
    println!("    → dmabuf，可以直接交给 KMS 做页翻转。");
    println!("  ✗ 不要用 Bind<Dmabuf>：它走 EGLImageTargetRenderbufferStorageOES，");
    println!("    NVIDIA 只支持 EGLImage 纹理、不支持 EGLImage renderbuffer。");
    println!("  · 两个会踩的前提：");
    println!("    ① config 必须支持 window surface（EGLContext::new_with_config +");
    println!("       PixelFormatRequirements，否则 eglCreateWindowSurface 报 EGL_BAD_CONFIG 0x3005）");
    println!("    ② gbm_surface 必须和 EGLDisplay 用同一个 gbm device 创建");
    println!("  仍未碰：drmSetMaster / 设模式 / 页翻转（这些要在自有 VT 上）。");
}

/// gbm_surface → EGL window surface → 渲染 → swap → 锁前缓冲 → dmabuf。
fn gbm_surface_probe(path: &str) -> Result<(u32, u32, Fourcc, Modifier, usize), String> {
    let (width, height) = (1920u32, 1080u32);
    let gbm = open_gbm(path).ok_or("打不开 gbm device")?;
    let gbm_surface = Arc::new(
        gbm.create_surface::<()>(
            width,
            height,
            gbm::Format::Argb8888,
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        )
        .map_err(|err| format!("创建 gbm_surface 失败：{err}"))?,
    );

    // SAFETY: 主线程；surface 自己持有 device 引用，display 拿走了 gbm 的所有权
    let display = unsafe { EGLDisplay::new(gbm) }.map_err(|err| format!("EGLDisplay 失败：{err}"))?;

    // config 必须支持 window surface：EGLContext::new() 的默认要求选出来的 config
    // 可能没有 EGL_WINDOW_BIT。和 smithay 的 winit 后端一样，先 10bit 再退 8bit。
    let gl_attributes = GlAttributes { version: (3, 0), profile: None, debug: false, vsync: false };
    let context =
        EGLContext::new_with_config(&display, gl_attributes, PixelFormatRequirements::_10_bit())
            .or_else(|_| {
                EGLContext::new_with_config(
                    &display,
                    gl_attributes,
                    PixelFormatRequirements::_8_bit(),
                )
            })
            .map_err(|err| format!("EGLContext 失败：{err}"))?;
    let mut renderer =
        unsafe { GlesRenderer::new(context) }.map_err(|err| format!("GlesRenderer 失败：{err}"))?;

    let egl_context = renderer.egl_context();
    let pixel_format = egl_context.pixel_format().unwrap_or(PixelFormat {
        hardware_accelerated: true,
        color_bits: 32,
        alpha_bits: 8,
        depth_bits: 0,
        stencil_bits: 0,
        stereoscopy: false,
        multisampling: None,
        srgb: false,
    });
    let config = egl_context.config_id();

    let mut egl_surface = unsafe {
        EGLSurface::new(
            &display,
            pixel_format,
            config,
            GbmEglSurface { surface: gbm_surface.clone() },
        )
    }
    .map_err(|err| format!("EGLSurface 失败：{err}"))?;

    let size: Size<i32, Physical> = (width as i32, height as i32).into();
    {
        let mut target =
            renderer.bind(&mut egl_surface).map_err(|err| format!("绑定窗口表面失败：{err}"))?;
        let mut frame = renderer
            .render(&mut target, size, Transform::Normal)
            .map_err(|err| format!("开始渲染失败：{err}"))?;
        frame
            .clear(Color32F::new(0.1, 0.6, 0.4, 1.0), &[Rectangle::from_size(size)])
            .map_err(|err| format!("清屏失败：{err}"))?;
        frame
            .finish()
            .map_err(|err| format!("提交失败：{err}"))?
            .wait()
            .map_err(|err| format!("同步失败：{err}"))?;
    }

    egl_surface.swap_buffers(None).map_err(|err| format!("swap_buffers 失败：{err}"))?;

    // SAFETY: 刚 swap 过，前缓冲一定存在；本进程独占这个 surface
    let bo = unsafe { gbm_surface.lock_front_buffer() }
        .map_err(|err| format!("lock_front_buffer 失败：{err}"))?;
    let buffer = GbmBuffer::from_bo(bo, true);
    let dmabuf = buffer.export().map_err(|err| format!("导出 dmabuf 失败：{err}"))?;

    Ok((
        dmabuf.width(),
        dmabuf.height(),
        dmabuf.format().code,
        dmabuf.format().modifier,
        dmabuf.num_planes(),
    ))
}

/// 对照实验：把 gbm 分配的 dmabuf 直接当渲染目标（smithay 的 `Bind<Dmabuf>`）。
/// 返回能成功的组合数——本机是 0。
fn bind_dmabuf_matrix(path: &str) -> usize {
    let Some(gbm) = open_gbm(path) else { return 0 };
    // SAFETY: 主线程
    let display = match unsafe { EGLDisplay::new(gbm) } {
        Ok(display) => display,
        Err(err) => {
            println!("  ✗ EGLDisplay 失败：{err}");
            return 0;
        }
    };
    let context = match EGLContext::new(&display) {
        Ok(context) => context,
        Err(err) => {
            println!("  ✗ EGLContext 失败：{err}");
            return 0;
        }
    };
    let mut renderer = match unsafe { GlesRenderer::new(context) } {
        Ok(renderer) => renderer,
        Err(err) => {
            println!("  ✗ GlesRenderer 失败：{err}");
            return 0;
        }
    };

    // 格式 × 修饰符 × 尺寸：NVIDIA 对"能当 FBO 附件的 EGLImage"很挑
    let candidates: &[(Fourcc, Modifier, u32, u32)] = &[
        (Fourcc::Argb8888, Modifier::Linear, 1920, 1080),
        (Fourcc::Argb8888, Modifier::Invalid, 1920, 1080),
        (Fourcc::Abgr8888, Modifier::Linear, 1920, 1080),
        (Fourcc::Abgr8888, Modifier::Invalid, 1920, 1080),
        (Fourcc::Xrgb8888, Modifier::Linear, 1920, 1080),
        (Fourcc::Xrgb8888, Modifier::Invalid, 1920, 1080),
        (Fourcc::Xbgr8888, Modifier::Linear, 1920, 1080),
        (Fourcc::Xbgr8888, Modifier::Invalid, 1920, 1080),
        (Fourcc::Argb8888, Modifier::Linear, 3840, 2160),
    ];

    let mut usable = 0;
    for (fourcc, modifier, width, height) in candidates {
        let Some(gbm) = open_gbm(path) else { return usable };
        let mut allocator =
            DmabufAllocator(GbmAllocator::new(gbm, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT));
        let mut buffer = match allocator.create_buffer(*width, *height, *fourcc, &[*modifier]) {
            Ok(buffer) => buffer,
            Err(err) => {
                println!("  ✗ {fourcc:?}/{modifier:?}/{width}x{height} 分配失败：{err}");
                continue;
            }
        };
        // 纹理导入（采样）能不能过——这一步本机是"可以"
        let imported = renderer.import_dmabuf(&buffer, None).is_ok();
        let size: Size<i32, Physical> = (*width as i32, *height as i32).into();
        let bound = (|| -> Result<(), String> {
            let mut target = renderer.bind(&mut buffer).map_err(|err| err.to_string())?;
            let mut frame = renderer
                .render(&mut target, size, Transform::Normal)
                .map_err(|err| err.to_string())?;
            frame
                .clear(Color32F::new(0.1, 0.6, 0.4, 1.0), &[Rectangle::from_size(size)])
                .map_err(|err| err.to_string())?;
            frame.finish().map_err(|err| err.to_string())?.wait().map_err(|err| err.to_string())
        })();
        match bound {
            Ok(()) => {
                usable += 1;
                println!("  ✓ {fourcc:?}/{modifier:?}/{width}x{height} 绑定成功");
            }
            Err(err) => println!(
                "  ✗ {fourcc:?}/{modifier:?}/{width}x{height} 绑定失败：{err}（纹理导入：{}）",
                if imported { "可以" } else { "不可以" }
            ),
        }
    }
    usable
}

fn open_gbm(path: &str) -> Option<GbmDevice<std::fs::File>> {
    let file = match std::fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("✗ 打不开 {path}：{err}（真实会话里由 logind 授权）");
            return None;
        }
    };
    match GbmDevice::new(file) {
        Ok(gbm) => Some(gbm),
        Err(err) => {
            eprintln!("✗ 创建 GbmDevice 失败：{err}");
            None
        }
    }
}
