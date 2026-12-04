//! 探针：在不碰 DRM master 的前提下，验证 **render node 上的 EGL/GLES 能起来**。
//!
//! 这是 DRM 后端的第一步（也最安全的一步）：
//! * 只用 `/dev/dri/renderD128` 这类渲染节点（或者干脆只用 EGL 设备枚举），
//!   不需要 master、不需要 logind 授权、不需要换 VT；
//! * 不影响正在跑的图形会话（Xorg / 宿主合成器）；
//! * 失败也只是这个进程退出，屏幕上什么都不会变。
//!
//! 跑法：
//! ```text
//! cargo run -p mojia-comp --example egl-probe
//! ```
//!
//! 输出能看到：EGL 设备数量与它们的 DRM 路径、GLES 能力、dmabuf 格式数量，
//! 以及一次真正的离屏渲染（清屏 + 读回）是否成功。

use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            gles::{GlesRenderer, GlesTexture},
            Bind, Color32F, ExportMem, Frame, ImportDma, Offscreen, Renderer,
        },
    },
    utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform},
};

fn main() {
    let devices: Vec<EGLDevice> = match EGLDevice::enumerate() {
        Ok(devices) => devices.collect(),
        Err(err) => {
            eprintln!("✗ EGL 设备枚举失败：{err}");
            eprintln!("  （NVIDIA 需要 nvidia-drm 与 EGL_EXT_device_enumeration；无显卡的容器里常见）");
            std::process::exit(1);
        }
    };

    println!("EGL 设备：{} 个", devices.len());
    for (index, device) in devices.iter().enumerate() {
        println!(
            "  [{index}] drm={:?} render={:?}",
            device.drm_device_path().ok(),
            device.render_device_path().ok(),
        );
    }

    let Some(device) = devices.into_iter().next() else {
        eprintln!("✗ 没有可用的 EGL 设备");
        std::process::exit(1);
    };

    // SAFETY: 这些 EGL 调用要求同一时刻只有一个线程持有 context（本进程只有主线程）
    let display = match unsafe { EGLDisplay::new(device) } {
        Ok(display) => display,
        Err(err) => {
            eprintln!("✗ 创建 EGLDisplay 失败：{err}");
            std::process::exit(1);
        }
    };

    let context = match EGLContext::new(&display) {
        Ok(context) => context,
        Err(err) => {
            eprintln!("✗ 创建 EGLContext 失败：{err}");
            std::process::exit(1);
        }
    };

    // 这一步会真的加载 GLES 并查询 GL_VERSION / 扩展，等于"驱动通了"的证据
    // SAFETY: 主线程独占，context 刚刚创建、没有别的线程在用
    match unsafe { GlesRenderer::supported_capabilities(&context) } {
        Ok(capabilities) => println!("✓ GLES 已加载，能力：{capabilities:?}"),
        Err(err) => {
            eprintln!("✗ 加载 GLES 失败：{err}");
            std::process::exit(1);
        }
    }

    let mut renderer = match unsafe { GlesRenderer::new(context) } {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("✗ 创建 GlesRenderer 失败：{err}");
            std::process::exit(1);
        }
    };

    let formats = renderer.dmabuf_formats();
    println!("dmabuf 格式：{} 种（DRM 后端要靠它们做零拷贝上屏）", formats.iter().count());

    // ---- 一次真正的离屏渲染：清屏 → 读回 ----
    let size: Size<i32, Physical> = (256, 256).into();
    let buffer_size: Size<i32, BufferCoord> = (256, 256).into();
    let mut texture =
        match <GlesRenderer as Offscreen<GlesTexture>>::create_buffer(
            &mut renderer,
            Fourcc::Abgr8888,
            buffer_size,
        ) {
            Ok(texture) => texture,
            Err(err) => {
                eprintln!("✗ 创建离屏纹理失败：{err}");
                std::process::exit(1);
            }
        };

    let mut target = match renderer.bind(&mut texture) {
            Ok(target) => target,
            Err(err) => {
                eprintln!("✗ 绑定离屏纹理失败：{err}");
                std::process::exit(1);
            }
    };
    {
        let mut frame = match renderer.render(&mut target, size, Transform::Normal) {
            Ok(frame) => frame,
            Err(err) => {
                eprintln!("✗ 开始渲染失败：{err}");
                std::process::exit(1);
            }
        };
        if let Err(err) = frame.clear(Color32F::new(0.2, 0.4, 0.6, 1.0), &[Rectangle::from_size(size)]) {
            eprintln!("✗ 清屏失败：{err}");
            std::process::exit(1);
        }
        let finished = frame.finish().map_err(|err| err.to_string());
        if let Err(err) = finished.and_then(|sync| sync.wait().map_err(|err| err.to_string())) {
            eprintln!("✗ 提交渲染失败：{err}");
            std::process::exit(1);
        }
    }
    println!("✓ 离屏渲染（清屏 + 提交）成功");

    match renderer.copy_framebuffer(&target, Rectangle::from_size(buffer_size), Fourcc::Abgr8888) {
        Ok(mapping) => {
            println!(
                "✓ 读回成功：{}x{}",
                smithay::backend::renderer::Texture::width(&mapping),
                smithay::backend::renderer::Texture::height(&mapping)
            );
        }
        Err(err) => println!("△ 读回不支持（不影响上屏）：{err}"),
    }

    kms_probe();

    println!("结论：这个 GPU 上的 EGL/GLES + 离屏渲染可用 → DRM 后端有戏。");
}

/// 第二部分：**不开 master** 地查询 KMS 资源（connector / 模式 / CRTC）。
///
/// 这一段回答的是"DRM 后端能不能在不接管屏幕的情况下先把信息读全"。
/// 读 `GETRESOURCES` / `GETCONNECTOR` 不需要 master；只有真正改模式、页翻转才需要。
fn kms_probe() {
    use smithay::reexports::drm::control::{connector::State, Device as ControlDevice};

    struct Card(std::fs::File);
    impl std::os::fd::AsFd for Card {
        fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
            self.0.as_fd()
        }
    }
    impl smithay::reexports::drm::Device for Card {}
    impl ControlDevice for Card {}

    let path = "/dev/dri/card1";
    let file = match std::fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(err) => {
            println!("△ 打不开 {path}：{err}（DRM 后端运行时会由 logind 授权）");
            return;
        }
    };
    let card = Card(file);

    let resources = match card.resource_handles() {
        Ok(resources) => resources,
        Err(err) => {
            println!("△ 查询 KMS 资源失败：{err}（没 master 时某些驱动会拒绝）");
            return;
        }
    };
    println!(
        "KMS：{} 个 connector / {} 个 CRTC / {} 个 framebuffer",
        resources.connectors().len(),
        resources.crtcs().len(),
        resources.framebuffers().len()
    );

    for handle in resources.connectors() {
        // force_probe = false：只是问一句，别去动硬件
        let Ok(info) = card.get_connector(*handle, false) else { continue };
        let state = match info.state() {
            State::Connected => "已连接",
            State::Disconnected => "未连接",
            State::Unknown => "未知",
        };
        let mode = info
            .modes()
            .first()
            .map(|mode| format!("{}x{}@{}", mode.size().0, mode.size().1, mode.vrefresh()));
        println!(
            "  connector {:?} · {state} · 模式 {} 个{}",
            info.interface(),
            info.modes().len(),
            mode.map(|mode| format!(" · 首选 {mode}")).unwrap_or_default()
        );
    }
}
