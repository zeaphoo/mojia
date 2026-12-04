//! 探针（第二步）：把 DRM 后端真正要用的那条链串起来——**GBM + EGL + 扫描缓冲**。
//!
//! 和 `egl-probe` 的区别：那个走的是 `EGLDevice`（由 EGL 自己枚举 GPU），
//! 这个是 DRM 后端的真实路径：
//!
//! ```text
//! /dev/dri/card1 ──▶ GbmDevice ──▶ EGLDisplay(GBM) ──▶ EGLContext ──▶ GlesRenderer
//!                        └────────▶ GbmAllocator ──▶ scanout 缓冲 ──▶ dmabuf 导出
//! ```
//!
//! 仍然**不拿 DRM master、不设模式、不换 VT**：
//! * `gbm::Device` 只要求 fd 可读写，不要求 master；
//! * 分配/渲染的是自己的 buffer，没上屏；
//! * 做完就退出，Xorg 那边毫无感觉。
//!
//! 跑法：`cargo run -p mojia-comp --example drm-probe`

use std::fs::OpenOptions;

use smithay::{
    backend::{
        allocator::{
            dmabuf::DmabufAllocator,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Allocator, Buffer, Fourcc, Modifier,
        },
        egl::{EGLContext, EGLDisplay},
        renderer::{
            gles::GlesRenderer, Bind, Color32F, Frame, ImportDma, Renderer,
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
};

fn open_gbm(path: &str) -> Option<GbmDevice<std::fs::File>> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("✗ 打不开 {path}：{err}");
            eprintln!("  （真实会话里由 logind 授权，这里只是探针）");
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

fn main() {
    println!("== DRM 后端链路探针（不拿 master）==\n");

    // ---- 1) 打开主设备节点，包成 GBM device ----
    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/dri/card1".to_string());

    // 开两次：EGL 要独占一个 GbmDevice 的所有权，分配器要另一个。
    // 这不是 master，只是两个普通的 fd。
    let gbm_for_egl = match open_gbm(&path) {
        Some(gbm) => gbm,
        None => std::process::exit(1),
    };

    // ---- 2) GBM 平台上的 EGL ----
    // SAFETY: 主线程独占；GbmDevice 活得比 display 久（声明顺序在前，drop 顺序在后）
    let display = match unsafe { EGLDisplay::new(gbm_for_egl) } {
        Ok(display) => display,
        Err(err) => {
            eprintln!("✗ EGLDisplay(GBM) 创建失败：{err}");
            eprintln!("  这是 NVIDIA 上最可能失败的一步：需要 EGL_KHR_platform_gbm");
            std::process::exit(1);
        }
    };
    println!("✓ EGLDisplay（GBM 平台）就绪");

    let context = match EGLContext::new(&display) {
        Ok(context) => context,
        Err(err) => {
            eprintln!("✗ EGLContext 创建失败：{err}");
            std::process::exit(1);
        }
    };
    let mut renderer = match unsafe { GlesRenderer::new(context) } {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("✗ GlesRenderer 创建失败：{err}");
            std::process::exit(1);
        }
    };
    println!("✓ EGLContext + GlesRenderer 就绪");

    // ---- 3) 扫描缓冲矩阵：哪些 (修饰符, 尺寸, 用途) 组合真的能"绑成渲染目标"----
    //
    // NVIDIA 上这一步最容易出问题：gbm 分配的 dmabuf 要作为 EGLImage 导入当渲染目标，
    // 修饰符/格式/尺寸都可能被拒。探针把组合都试一遍，输出成表——这决定了
    // DRM 后端该用哪种分配方式（GbmAllocator 还是 gbm_surface）。
    // 格式矩阵：NVIDIA 对"能当 FBO 附件的 EGLImage 格式"很挑（ARGB 常见会被拒），
    // 而这一步决定了 DRM 后端该用哪种 scanout 格式。
    let candidates: &[(&str, Fourcc, Modifier, u32, u32, GbmBufferFlags)] = &[
        ("ARGB8888 linear", Fourcc::Argb8888, Modifier::Linear, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("ARGB8888 implicit", Fourcc::Argb8888, Modifier::Invalid, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("ABGR8888 linear", Fourcc::Abgr8888, Modifier::Linear, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("ABGR8888 implicit", Fourcc::Abgr8888, Modifier::Invalid, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("XRGB8888 linear", Fourcc::Xrgb8888, Modifier::Linear, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("XRGB8888 implicit", Fourcc::Xrgb8888, Modifier::Invalid, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("XBGR8888 linear", Fourcc::Xbgr8888, Modifier::Linear, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("XBGR8888 implicit", Fourcc::Xbgr8888, Modifier::Invalid, 1920, 1080, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        ("ARGB8888 4K", Fourcc::Argb8888, Modifier::Linear, 3840, 2160, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
    ];

    let mut usable = 0;
    for (label, fourcc, modifier, width, height, flags) in candidates {
        let Some(gbm) = open_gbm(&path) else { std::process::exit(1) };
        let mut allocator = DmabufAllocator(GbmAllocator::new(gbm, *flags));
        let size: Size<i32, Physical> = (*width as i32, *height as i32).into();

        let mut buffer = match allocator.create_buffer(*width, *height, *fourcc, &[*modifier]) {
            Ok(buffer) => buffer,
            Err(err) => {
                println!("  ✗ {label:<16} 分配失败：{err}");
                continue;
            }
        };

        // 先看能不能当纹理导入（页翻转之后客户端还要能采样它）
        let imported = renderer.import_dmabuf(&buffer, None).is_ok();

        let bound = (|| -> Result<(), String> {
            let mut target = renderer.bind(&mut buffer).map_err(|err| err.to_string())?;
            let mut frame = renderer.render(&mut target, size, Transform::Normal).map_err(|err| err.to_string())?;
            frame
                .clear(Color32F::new(0.1, 0.6, 0.4, 1.0), &[Rectangle::from_size(size)])
                .map_err(|err| err.to_string())?;
            frame
                .finish()
                .map_err(|err| err.to_string())?
                .wait()
                .map_err(|err| err.to_string())
        })();

        match bound {
            Ok(()) => {
                usable += 1;
                println!(
                    "  ✓ {label:<16} 绑定+渲染 OK（导入纹理：{}）· {:?} 修饰符 {:?}",
                    if imported { "可以" } else { "不可以" },
                    fourcc,
                    buffer.format().modifier
                );
            }
            Err(err) => {
                println!(
                    "  ✗ {label:<16} 绑定失败：{err}（导入纹理：{}）",
                    if imported { "可以" } else { "不可以" }
                );
            }
        }
    }

    // ---- 4) dmabuf 属性（不管能不能绑，先看清格式）----
    if let Some(gbm) = open_gbm(&path) {
        let mut allocator = DmabufAllocator(GbmAllocator::new(gbm, GbmBufferFlags::RENDERING));
        if let Ok(buffer) = allocator.create_buffer(1920, 1080, Fourcc::Argb8888, &[Modifier::Linear]) {
            println!(
                "\n一块 1080p linear 缓冲：{}x{} · 格式 {:?} · 修饰符 {:?} · {} 个平面",
                buffer.width(),
                buffer.height(),
                buffer.format().code,
                buffer.format().modifier,
                buffer.num_planes()
            );
        }
    }

    if usable == 0 {
        println!("\n△ 没有任何组合能绑成渲染目标——DRM 后端要改用 gbm_surface（EGL 的 back buffer 路径）。");
    } else {
        println!("\n✓ {usable} 个组合可用：DRM 后端按这里挑格式/修饰符。");
    }

    println!("\n结论（NVIDIA 专有驱动）：");
    println!("  ✓ GBM device + GBM 平台的 EGL display/context/renderer 全都能起来");
    println!("  ✓ gbm 分配的 dmabuf 能当**纹理**导入（采样没问题）");
    println!("  ✗ 但当成**渲染目标**一律失败：smithay 的 Bind<Dmabuf> 走的是");
    println!("    EGLImageTargetRenderbufferStorageOES（EGLImage 渲染缓冲），");
    println!("    而 NVIDIA 只支持 EGLImage 纹理、不支持 EGLImage renderbuffer。");
    println!();
    println!("  → DRM 后端在 NVIDIA 上的正确姿势：用 gbm_surface + EGL window surface");
    println!("    （驱动自己管理的 back buffer）渲染，再 gbm_surface_lock_front_buffer");
    println!("    拿到 BO 交给 KMS。下一步就是在探针里实现 EGLNativeSurface for gbm::Surface。");
    println!("  仍未碰：drmSetMaster / 设模式 / 页翻转（需要在自有 VT 上）。");
}
