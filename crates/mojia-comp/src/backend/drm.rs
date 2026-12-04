//! DRM/KMS 后端（第一阶段：**会话与设备管理**）。
//!
//! 为什么分阶段：DRM 不是"打开一个 fd 就完事"，它牵扯三件互相独立的事：
//!
//! 1. **会话/权限**：显卡归 logind 管，进程要通过 libseat 拿设备；VT 切换时
//!    要把设备交回去（pause）再取回来（resume）。
//! 2. **设备枚举**：udev 告诉我们有哪些 GPU、热插拔时谁来了谁走了。
//! 3. **输出**：connector → encoder → CRTC → mode，再配合渲染（docs/22 §33/§34 已验证）。
//!
//! 这一步只做 1 + 2 + "读得到输出信息"，**不接管屏幕**：不设模式、不做页翻转。
//! 所以它能在正在使用的桌面里直接跑（Xorg 拿着 master 也没关系——我们只是查询），
//! 用 `mojia-comp --drm-check` 触发。
//!
//! 第二阶段才把 3 接上（`use_mode` + 页翻转 + vblank 循环），那一步必须跑在自己的 VT 上。
//!
//! 两个实测出来的规矩：
//! * `--drm-check` 的输出**只用 ASCII**：它常在 VT 上跑，控制台字体没有中文字形。
//! * **非 master 看不到 CRTC**：内核只对 master 报告 connector 当前绑定的 crtc，
//!   所以自检里 `crtc=-` 是正常的，不是 bug。

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;

use smithay::{
    backend::{
        allocator::gbm::GbmDevice,
        drm::{DrmDevice, DrmDeviceFd, DrmNode},
        egl::{EGLContext, EGLDisplay},
        renderer::{gles::GlesRenderer, ImportDma},
        session::{libseat::LibSeatSession, Session},
        udev::UdevBackend,
    },
    reexports::{
        drm::{
            control::{
                connector::{Handle as ConnectorHandle, State as ConnectorState},
                crtc, Device as ControlDevice, Mode,
            },
            Device as DrmDeviceTrait,
        },
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};

/// 一颗已经打开的 GPU。
pub struct Gpu {
    /// DRM 设备的身份（第二阶段建 Output 要用）
    #[allow(dead_code)]
    pub node: DrmNode,
    pub path: Option<std::path::PathBuf>,
    #[allow(dead_code)]
    pub gbm: GbmDevice<Arc<OwnedFd>>,
    /// 只有通过 libseat（logind）拿到设备时才创建：`DrmDevice` 会保存/恢复 CRTC 状态，
    /// 用"直接打开的只读 fd"创建它，drop 时会因为没权限恢复而报错（踩过）。
    pub drm: Option<smithay::backend::drm::DrmDevice>,
    pub renderer: GlesRenderer,
    pub outputs: Vec<OutputInfo>,
    /// true = fd 由 libseat（logind）交给我们；false = 自检模式下直接打开的
    pub via_session: bool,
}

impl Gpu {
    pub fn dmabuf_format_count(&self) -> usize {
        self.renderer.dmabuf_formats().iter().count()
    }
}

#[derive(Debug, Clone)]
pub struct OutputInfo {
    /// 原始 handle：第二阶段建 DrmSurface / 做页翻转要用
    pub connector_handle: ConnectorHandle,
    /// 只有 DRM master 才看得到（非 master 时恒为 None）
    pub crtc_handle: Option<crtc::Handle>,
    /// 首选模式（DRM `Mode`，含刷新率）
    pub mode: Option<Mode>,
    pub connector: String,
    pub connected: bool,
    pub crtc: Option<String>,
    pub preferred: Option<String>,
    pub modes: usize,
}

/// 会话 + 设备集合。
pub struct DrmManager {
    session: LibSeatSession,
    udev: UdevBackend,
    devices: HashMap<u64, Gpu>,
}

impl DrmManager {
    /// 打开会话并枚举所有 GPU。
    ///
    /// `allow_direct_open`：自检模式用。logind 会把 `TakeDevice` 拒掉（X 正占着设备），
    /// 这时退化成"直接打开一颗只读够用的 fd"——**只够查询**，接管输出时必须由会话交设备。
    pub fn new(seat: &str, allow_direct_open: bool) -> Result<Self, String> {
        let (session, _notifier) = LibSeatSession::new()
            .map_err(|err| format!("libseat 会话创建失败（没有 logind？）：{err}"))?;
        let udev = UdevBackend::new(seat).map_err(|err| format!("udev 后端创建失败：{err}"))?;

        let mut manager = DrmManager { session, udev, devices: HashMap::new() };
        let paths: Vec<(u64, std::path::PathBuf)> =
            manager.udev.device_list().map(|(id, path)| (id, path.to_path_buf())).collect();
        for (id, path) in paths {
            match manager.open_gpu(&path, allow_direct_open) {
                Ok(gpu) => {
                    manager.devices.insert(id, gpu);
                }
                Err(err) => tracing::warn!(path = %path.display(), %err, "打不开 GPU，跳过"),
            }
        }
        Ok(manager)
    }

    fn open_gpu(&mut self, path: &std::path::Path, allow_direct_open: bool) -> Result<Gpu, String> {
        let mut via_session = true;
        let fd: OwnedFd = match self.session.open(path, OFlags::RDWR | OFlags::CLOEXEC) {
            Ok(fd) => fd,
            Err(err) if allow_direct_open => {
                tracing::warn!(%err, "会话拒绝打开设备，自检退化为直接打开（仅够查询）");
                via_session = false;
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)
                    .map(OwnedFd::from)
                    .map_err(|err| format!("直接打开也失败：{err}"))?
            }
            Err(err) => return Err(format!("会话打不开设备：{err}")),
        };

        // 读输出拓扑要在把 fd 交给 GBM 之前做（用一份 dup 的 fd）
        let outputs = fd
            .try_clone()
            .map(|clone| read_outputs(&Card(clone)))
            .unwrap_or_default();

        let fd = Arc::new(fd);
        let gbm =
            GbmDevice::new(fd.clone()).map_err(|err| format!("GbmDevice 初始化失败：{err}"))?;
        // SAFETY: 主线程独占；gbm 与 display 都挂在这个 Gpu 里，display 先 drop
        let display = unsafe { EGLDisplay::new(gbm.clone()) }
            .map_err(|err| format!("EGLDisplay(GBM) 失败：{err}"))?;
        let context = EGLContext::new(&display).map_err(|err| format!("EGLContext 失败：{err}"))?;
        let renderer = unsafe { GlesRenderer::new(context) }
            .map_err(|err| format!("GlesRenderer 失败：{err}"))?;

        let node = DrmNode::from_path(path)
            .map_err(|err| format!("{} 不是 DRM 节点：{err}", path.display()))?;

        // 只有会话授权时才建 DrmDevice：它会保存/恢复 CRTC 状态，drop 时需要 master 权限
        let drm = if via_session {
            let drm_fd = DrmDeviceFd::new(DeviceFd::from(
                fd.try_clone().map_err(|err| format!("dup 设备 fd 失败：{err}"))?,
            ));
            match DrmDevice::new(drm_fd, false) {
                Ok((device, _notifier)) => Some(device),
                Err(err) => {
                    tracing::warn!(%err, "DrmDevice 初始化失败（继续只做查询）");
                    None
                }
            }
        } else {
            None
        };

        Ok(Gpu { node, path: Some(path.to_path_buf()), gbm, renderer, drm, outputs, via_session })
    }

    #[allow(dead_code)]
    pub fn devices(&self) -> impl Iterator<Item = &Gpu> {
        self.devices.values()
    }

    #[allow(dead_code)]
    pub fn session(&self) -> &LibSeatSession {
        &self.session
    }

    #[allow(dead_code)]
    pub fn udev(&self) -> &UdevBackend {
        &self.udev
    }
}

/// 一个只用来读 KMS 拓扑的 control device（不拿 master、不改任何状态）。
struct Card(OwnedFd);

impl AsFd for Card {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl DrmDeviceTrait for Card {}
impl ControlDevice for Card {}

fn read_outputs(card: &Card) -> Vec<OutputInfo> {
    let Ok(resources) = card.resource_handles() else { return Vec::new() };
    let mut outputs = Vec::new();
    for handle in resources.connectors().iter().copied() {
        let Ok(info) = card.get_connector(handle, false) else { continue };
        let crtc = current_crtc(card, info.current_encoder());
        let preferred = info
            .modes()
            .first()
            .map(|mode| format!("{}x{}@{}", mode.size().0, mode.size().1, mode.vrefresh()));
        outputs.push(OutputInfo {
            connector_handle: handle,
            crtc_handle: current_crtc_handle(card, info.current_encoder()),
            mode: info.modes().first().copied(),
            connector: format!("{:?}", info.interface()),
            connected: info.state() == ConnectorState::Connected,
            crtc,
            preferred,
            modes: info.modes().len(),
        });
    }
    // 已连接的排前面，其余按名字
    outputs.sort_by(|a, b| {
        b.connected.cmp(&a.connected).then_with(|| a.connector.cmp(&b.connector))
    });
    outputs
}

fn current_crtc_handle(
    card: &Card,
    encoder: Option<smithay::reexports::drm::control::encoder::Handle>,
) -> Option<crtc::Handle> {
    let encoder = encoder?;
    card.get_encoder(encoder).ok()?.crtc()
}

fn current_crtc(
    card: &Card,
    encoder: Option<smithay::reexports::drm::control::encoder::Handle>,
) -> Option<String> {
    // 非 master 时这里恒为 None（内核只对 master 报告），所以 `-` 是正常结果
    current_crtc_handle(card, encoder).map(|crtc| format!("{crtc:?}"))
}

/// 第二阶段：**真的接管一个输出**（`use_mode` + 页翻转）。
///
/// 必须在自己的 VT 上跑（设备要由 logind 交给我们），并且会**暂时占满整屏**：
/// 依次显示 红 → 绿 → 蓝，每帧约 0.9 秒，然后退出。
///
/// 渲染用的是 §33/§34 验证过的路径：`gbm_surface` + EGL window surface，
/// 拿到的 dmabuf 通过 `framebuffer_from_dmabuf` 变成 KMS framebuffer 再交给 CRTC。
pub fn takeover(seat: &str) -> Result<(), String> {
    println!("== DRM takeover test: modeset + page flip (needs its own VT) ==\n");

    let mut manager = DrmManager::new(seat, false)?;
    println!("OK   libseat session ready (seat = {seat})");

    // 找一块"有会话授权 + 有已连接输出"的 GPU
    let mut picked = None;
    let mut ids: Vec<u64> = manager.devices.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let Some(gpu) = manager.devices.get_mut(&id) else { continue };
        if gpu.drm.is_none() {
            continue;
        }
        let has_output = gpu
            .outputs
            .iter()
            .any(|output| output.connected && output.crtc_handle.is_some() && output.mode.is_some());
        if has_output {
            picked = Some(id);
            break;
        }
    }
    let Some(id) = picked else {
        println!("FAIL no GPU with an active connected output (and session-granted fd)");
        println!("     run this on your own VT: Ctrl+Alt+F3, log in, then run again");
        return Ok(());
    };

    // 把需要的东西拿出来（避免同时借用 manager 与 renderer）
    let gpu = manager.devices.get_mut(&id).ok_or("GPU 消失了")?;
    let output = gpu
        .outputs
        .iter()
        .find(|output| output.connected && output.crtc_handle.is_some() && output.mode.is_some())
        .ok_or("找不到已连接输出")?
        .clone();
    let crtc = output.crtc_handle.ok_or("没有 CRTC")?;
    let mode = output.mode.ok_or("没有模式")?;
    let (width, height) = mode.size();
    println!(
        "OK   output: {} crtc={crtc:?} mode={}x{}@{}",
        output.connector,
        width,
        height,
        mode.vrefresh()
    );

    // 先把 DrmDevice 取出来（它和 gpu 的其他字段要同时可变借用），结束时放回去，
    // 好让它的 Drop 恢复 CRTC 状态
    let mut drm_device = gpu.drm.take().ok_or("GPU 没有 DrmDevice（会话没授权？）")?;
    let surface = drm_device
        .create_surface(crtc, mode, &[output.connector_handle])
        .map_err(|err| format!("create_surface 失败：{err}"))?;
    println!("OK   DrmSurface created (plane {:?})", surface.plane());

    // 三块缓冲，各画一种颜色：避免 lock_front_buffer 的释放时序问题
    let colors: [(&str, [f32; 4]); 3] = [
        ("RED", [0.85, 0.10, 0.10, 1.0]),
        ("GREEN", [0.10, 0.70, 0.20, 1.0]),
        ("BLUE", [0.15, 0.25, 0.85, 1.0]),
    ];

    let mut flipped_once = false;
    for (name, color) in colors {
        let dmabuf = match render_to_dmabuf(gpu, (width, height), color) {
            Ok(dmabuf) => dmabuf,
            Err(err) => {
                println!("FAIL render to dmabuf: {err}");
                return Ok(());
            }
        };
        let framebuffer = match smithay::backend::drm::gbm::framebuffer_from_dmabuf(
            drm_device.device_fd(),
            &gpu.gbm,
            &dmabuf,
            true,
            true,
        ) {
            Ok(framebuffer) => framebuffer,
            Err(err) => {
                println!("FAIL framebuffer_from_dmabuf: {err}");
                return Ok(());
            }
        };

        let plane = smithay::backend::drm::PlaneState {
            handle: surface.plane(),
            config: Some(smithay::backend::drm::PlaneConfig {
                src: smithay::utils::Rectangle::from_size(smithay::utils::Size::<
                    f64,
                    smithay::utils::Buffer,
                >::from((
                    f64::from(width), f64::from(height)
                ))),
                dst: smithay::utils::Rectangle::from_size(smithay::utils::Size::<
                    i32,
                    smithay::utils::Physical,
                >::from((
                    i32::from(width), i32::from(height)
                ))),
                transform: smithay::utils::Transform::Normal,
                alpha: 1.0,
                damage_clips: None,
                fb: *framebuffer.as_ref(),
                fence: None,
            }),
        };

        let result = if flipped_once {
            surface.page_flip([plane], true)
        } else {
            surface.commit([plane], true)
        };
        match result {
            Ok(()) => {
                println!("OK   {} {} ({width}x{height})", if flipped_once { "page_flip" } else { "modeset+commit" }, name);
                flipped_once = true;
            }
            Err(err) => {
                println!("FAIL commit/page_flip {}: {err}", name);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
    }

    // 放回去：DrmDevice 的 Drop 会把 CRTC 恢复到我们接管之前的状态
    gpu.drm = Some(drm_device);

    println!("\nDone. Press Ctrl+Alt+F2 to go back to the desktop.");
    Ok(())
}

/// 用 gbm_surface + EGL window surface 渲染一帧纯色，返回可上屏的 dmabuf。
fn render_to_dmabuf(
    gpu: &mut Gpu,
    (width, height): (u16, u16),
    color: [f32; 4],
) -> Result<smithay::backend::allocator::dmabuf::Dmabuf, String> {
    use smithay::{
        backend::{
            allocator::{dmabuf::AsDmabuf, gbm::GbmBuffer, gbm::GbmBufferFlags},
            egl::{native::EGLNativeSurface, EGLSurface},
            renderer::{Bind, Frame, Renderer},
        },
        reexports::gbm::{self, AsRaw},
        utils::{Physical, Rectangle, Size, Transform},
    };

    struct Wrap(Arc<gbm::Surface<()>>);
    unsafe impl EGLNativeSurface for Wrap {
        unsafe fn create(
            &self,
            display: &std::sync::Arc<smithay::backend::egl::display::EGLDisplayHandle>,
            config: smithay::backend::egl::ffi::egl::types::EGLConfig,
        ) -> Result<*const std::ffi::c_void, smithay::backend::egl::EGLError> {
            let surface = unsafe {
                smithay::backend::egl::ffi::egl::CreatePlatformWindowSurfaceEXT(
                    display.handle,
                    config,
                    self.0.as_raw() as *mut std::ffi::c_void,
                    std::ptr::null(),
                )
            };
            if surface.is_null() {
                return Err(smithay::backend::egl::EGLError::BadSurface);
            }
            Ok(surface)
        }
    }

    let gbm_surface = Arc::new(
        gpu.gbm
            .create_surface::<()>(
                u32::from(width),
                u32::from(height),
                gbm::Format::Argb8888,
                GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
            )
            .map_err(|err| format!("创建 gbm_surface 失败：{err}"))?,
    );

    // EGLDisplay 在 Gpu 里已经建好；这里只需要 surface，绑定用的是同一个 context 的 config
    let egl_context = gpu.renderer.egl_context();
    let pixel_format = egl_context.pixel_format().ok_or("EGL context 没有 pixel format")?;
    let config = egl_context.config_id();

    let mut egl_surface = unsafe {
        EGLSurface::new(
            gpu.renderer.egl_context().display(),
            pixel_format,
            config,
            Wrap(gbm_surface.clone()),
        )
    }
    .map_err(|err| format!("EGLSurface 失败：{err}"))?;

    let size: Size<i32, Physical> = (i32::from(width), i32::from(height)).into();
    {
        let mut target =
            gpu.renderer.bind(&mut egl_surface).map_err(|err| format!("bind 失败：{err}"))?;
        let mut frame = gpu
            .renderer
            .render(&mut target, size, Transform::Normal)
            .map_err(|err| format!("render 失败：{err}"))?;
        frame
            .clear(
                smithay::backend::renderer::Color32F::new(color[0], color[1], color[2], color[3]),
                &[Rectangle::from_size(size)],
            )
            .map_err(|err| format!("clear 失败：{err}"))?;
        frame
            .finish()
            .map_err(|err| format!("finish 失败：{err}"))?
            .wait()
            .map_err(|err| format!("wait 失败：{err}"))?;
    }
    egl_surface.swap_buffers(None).map_err(|err| format!("swap_buffers 失败：{err}"))?;

    // SAFETY: 刚 swap 过；这块 surface 由本函数独占
    let bo = unsafe { gbm_surface.lock_front_buffer() }
        .map_err(|err| format!("lock_front_buffer 失败：{err}"))?;
    let buffer = GbmBuffer::from_bo(bo, true);
    buffer.export().map_err(|err| format!("导出 dmabuf 失败：{err}"))
}

/// `--drm-check`：只报告，不改状态。输出 **ASCII only**（会跑在控制台上）。
pub fn check(seat: &str) -> Result<(), String> {
    println!("== DRM backend self-check (read-only: no modeset, no page flip) ==\n");

    let manager = DrmManager::new(seat, true)?;
    println!("OK   libseat session ready (seat = {seat})");

    let mut gpus = 0;
    let mut connector_count = 0;
    let mut connected = 0;
    let mut ids: Vec<u64> = manager.devices.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let Some(gpu) = manager.devices.get(&id) else { continue };
        gpus += 1;
        println!(
            "\nGPU {id}: {}",
            gpu.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "?".into())
        );
        println!(
            "  opened via {} · EGL/GLES ready · {} dmabuf formats",
            if gpu.via_session { "libseat" } else { "direct fd (check mode)" },
            gpu.dmabuf_format_count()
        );
        for output in &gpu.outputs {
            connector_count += 1;
            if output.connected {
                connected += 1;
            }
            println!(
                "  {:<12} {:<13} crtc={:<20} modes={:<3}{}",
                output.connector,
                if output.connected { "connected" } else { "disconnected" },
                output.crtc.as_deref().unwrap_or("-"),
                output.modes,
                output
                    .preferred
                    .as_deref()
                    .map(|mode| format!(" preferred={mode}"))
                    .unwrap_or_default()
            );
        }
    }

    if gpus == 0 {
        println!("\nFAIL no GPU found in udev");
        return Ok(());
    }
    println!("\nOK   {gpus} GPU(s), {connector_count} connector(s), {connected} connected");
    if connected == 0 {
        println!("WARN no connected output - is a monitor plugged in?");
    }
    println!("Note: crtc=- is expected without DRM master (the kernel only reports it to the master).");
    println!("Next step (phase 2): use_mode + page flip, which needs its own VT.");
    Ok(())
}
