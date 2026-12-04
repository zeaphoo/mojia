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

/// 控制台 + 文件双写。
///
/// 为什么需要：VT 上跑的时候，控件台输出经常被 fbcon 的重绘/滚屏弄乱（实测见过
/// 上一次的输出混进这一次），用户还要拍照才能回传。写一份到 `~/mojia-drm.log`，
/// 切回桌面 `cat` 一下就能完整贴回来。
struct Log {
    file: Option<std::fs::File>,
    path: Option<std::path::PathBuf>,
}

impl Log {
    fn new(name: &str) -> Self {
        let path = std::env::var_os("HOME").map(|home| {
            let mut path = std::path::PathBuf::from(home);
            path.push(name);
            path
        });
        let file = path.as_ref().and_then(|path| std::fs::File::create(path).ok());
        Self { file, path }
    }

    fn line(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        println!("{text}");
        if let Some(file) = self.file.as_mut() {
            use std::io::Write;
            let _ = writeln!(file, "{text}");
            let _ = file.flush();
        }
    }

    fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }
}

/// 怎么拿设备 fd。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// 只允许 libseat（logind）交设备——真后端最终要这样。
    Session,
    /// 先试 libseat，拿不到/当不了 master 就退化成直接打开（自检与冒烟测试用）。
    SessionThenDirect,
}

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
    /// true = fd 由 libseat（logind）交给我们；false = 直接打开的
    pub via_session: bool,
    /// 我们是不是这块卡的 DRM master（改状态的前提）
    pub master: bool,
    /// 打开过程中值得报告的一句话（master 为什么没拿到等）
    pub notes: Vec<String>,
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
    /// libseat 的事件源（Enable/Disable）。**必须插进 event loop 并 dispatch**：
    /// 只有 Enable 被处理过，libseat 才会认为会话 active、才会替我们
    /// `drmSetMaster`。这正是"非 root 拿不到 master"的根因（docs/22 §41）。
    #[allow(dead_code)]
    event_loop: Option<smithay::reexports::calloop::EventLoop<'static, ()>>,
    udev: UdevBackend,
    devices: HashMap<u64, Gpu>,
}

impl DrmManager {
    /// 打开会话并枚举所有 GPU。
    ///
    /// `allow_direct_open`：自检模式用。logind 会把 `TakeDevice` 拒掉（X 正占着设备），
    /// 这时退化成"直接打开一颗只读够用的 fd"——**只够查询**，接管输出时必须由会话交设备。
    pub fn new(seat: &str, mode: OpenMode) -> Result<Self, String> {
        let (session, notifier) = LibSeatSession::new()
            .map_err(|err| format!("libseat 会话创建失败（没有 logind？）：{err}"))?;
        let udev = UdevBackend::new(seat).map_err(|err| format!("udev 后端创建失败：{err}"))?;

        // **关键一步**：把 notifier 插进 event loop 并 dispatch 一小会儿。
        // libseat 只有在处理过 Enable 事件后才会 `drmSetMaster`；
        // 不 dispatch 的话 `is_active()` 永远是 false，非 root 就永远拿不到 master。
        let mut event_loop: smithay::reexports::calloop::EventLoop<'static, ()> =
            smithay::reexports::calloop::EventLoop::try_new()
                .map_err(|err| format!("临时 event loop 创建失败：{err}"))?;
        event_loop
            .handle()
            .insert_source(notifier, |event, _, _| {
                tracing::info!(?event, "会话事件");
            })
            .map_err(|err| format!("插入会话事件源失败：{err}"))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
        while !session.is_active() && std::time::Instant::now() < deadline {
            event_loop
                .dispatch(Some(std::time::Duration::from_millis(50)), &mut ())
                .map_err(|err| format!("dispatch 失败：{err}"))?;
        }
        tracing::info!(active = session.is_active(), "libseat 会话状态");

        let mut manager = DrmManager {
            session,
            event_loop: Some(event_loop),
            udev,
            devices: HashMap::new(),
        };
        let paths: Vec<(u64, std::path::PathBuf)> =
            manager.udev.device_list().map(|(id, path)| (id, path.to_path_buf())).collect();
        for (id, path) in paths {
            match manager.open_gpu(&path, mode) {
                Ok(gpu) => {
                    manager.devices.insert(id, gpu);
                }
                Err(err) => tracing::warn!(path = %path.display(), %err, "打不开 GPU，跳过"),
            }
        }
        Ok(manager)
    }

    fn open_gpu(&mut self, path: &std::path::Path, mode: OpenMode) -> Result<Gpu, String> {
        let mut notes: Vec<String> = Vec::new();

        // 1) 先走会话
        let mut via_session = true;
        let mut fd = match self.session.open(path, OFlags::RDWR | OFlags::CLOEXEC) {
            Ok(fd) => fd,
            Err(err) => {
                notes.push(format!("libseat open failed: {err}"));
                if mode == OpenMode::Session {
                    return Err(format!("会话打不开设备：{err}"));
                }
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)
                    .map(OwnedFd::from)
                    .map_err(|err| format!("直接打开也失败：{err}"))?
            }
        };

        // 2) 试着当 master（dup 的 fd 共享同一个 file description，所以拿到的就是这份 fd 的 master）
        let mut master = match acquire_master(&fd) {
            Ok(()) => true,
            Err(err) => {
                // 可能已经是 master 了（logind 替我们设过），复核一次
                let already = is_master(&fd);
                notes.push(format!(
                    "drmSetMaster on session fd: {err}（is_master={already}）"
                ));
                already
            }
        };

        // 3) 拿不到 master 且允许回退 → 直接打开再试一次（ACL 允许：活动会话的用户有 rw）
        if !master && mode == OpenMode::SessionThenDirect {
            match std::fs::OpenOptions::new().read(true).write(true).open(path) {
                Ok(file) => {
                    let direct: OwnedFd = OwnedFd::from(file);
                    let ok = acquire_master(&direct).is_ok() || is_master(&direct);
                    if ok {
                        fd = direct;
                        via_session = false;
                        master = true;
                        notes.push("direct fd became master".into());
                    } else {
                        notes.push("direct fd could not become master either".into());
                    }
                }
                Err(err) => notes.push(format!("direct open failed: {err}")),
            }
        }

        for note in &notes {
            tracing::debug!(path = %path.display(), %note, "DRM 打开过程");
        }

        // 4) 读输出拓扑（用一份独立 fd，别动主 fd 的状态）
        let outputs = fd.try_clone().map(|clone| read_outputs(&Card(clone))).unwrap_or_default();

        let fd = Arc::new(fd);
        let gbm =
            GbmDevice::new(fd.clone()).map_err(|err| format!("GbmDevice 初始化失败：{err}"))?;
        // SAFETY: 主线程独占；gbm 与 display 都挂在这个 Gpu 里，display 先 drop
        let display = unsafe { EGLDisplay::new(gbm.clone()) }
            .map_err(|err| format!("EGLDisplay(GBM) 失败：{err}"))?;
        // **必须用 new_with_config**：`EGLContext::new` 选出的 config 可能没有
        // EGL_WINDOW_BIT，后来建 window surface 会失败（EGL_BAD_CONFIG 0x3005），
        // 而且 `pixel_format()` 会是 None（docs/22 §34 踩过）。
        let gl_attributes = smithay::backend::egl::context::GlAttributes {
            version: (3, 0),
            profile: None,
            debug: false,
            vsync: false,
        };
        let context = EGLContext::new_with_config(
            &display,
            gl_attributes,
            smithay::backend::egl::context::PixelFormatRequirements::_10_bit(),
        )
        .or_else(|_| {
            EGLContext::new_with_config(
                &display,
                gl_attributes,
                smithay::backend::egl::context::PixelFormatRequirements::_8_bit(),
            )
        })
        .map_err(|err| format!("EGLContext 失败：{err}"))?;
        let renderer = unsafe { GlesRenderer::new(context) }
            .map_err(|err| format!("GlesRenderer 失败：{err}"))?;

        let node = DrmNode::from_path(path)
            .map_err(|err| format!("{} 不是 DRM 节点：{err}", path.display()))?;

        // 5) DrmDevice（能改状态的那个）：只有 master 才建，否则它的 Drop 会报权限错误
        let drm = if master {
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

        Ok(Gpu {
            node,
            path: Some(path.to_path_buf()),
            gbm,
            renderer,
            drm,
            outputs,
            via_session,
            master,
            notes,
        })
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

/// 试着让这份 fd 成为 DRM master（dup 出来的 fd 共享同一个 file description，
/// 所以成功之后原 fd 也就是 master 了）。
///
/// 注意：fd 如果**已经是** master（logind 的 `TakeDevice` 有可能替我们做过），
/// 再调 `drmSetMaster` 可能返回 EINVAL——那不代表失败，所以还要用
/// [`is_master`] 复核一次。
fn acquire_master(fd: &OwnedFd) -> Result<(), String> {
    match fd.try_clone() {
        Ok(clone) => {
            let card = Card(clone);
            card.acquire_master_lock().map_err(|err| err.to_string())
        }
        Err(err) => Err(format!("dup 失败：{err}")),
    }
}

/// 判断"我们是不是 master"：内核只对 master 报告 connector 当前绑定的
/// encoder/crtc，所以能读到就是 master（非 master 时恒为 None）。
fn is_master(fd: &OwnedFd) -> bool {
    let Ok(clone) = fd.try_clone() else { return false };
    let card = Card(clone);
    let Ok(resources) = card.resource_handles() else { return false };
    resources.connectors().iter().copied().any(|handle| {
        card.get_connector(handle, false)
            .map(|info| info.current_encoder().is_some())
            .unwrap_or(false)
    })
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
    let mut log = Log::new("mojia-drm.log");
    log.line("== DRM takeover test: modeset + page flip (needs its own VT) ==");
    log.line("");
    if let Some(path) = log.path() {
        let path = path.display().to_string();
        log.line(format!("(full log is also written to {path})"));
        log.line("");
    }

    let mut manager = DrmManager::new(seat, OpenMode::SessionThenDirect)?;
    log.line(format!("OK   libseat session ready (seat = {seat})"));
    log.line(format!("     session active = {}", manager.session.is_active()));

    // 找一块"已经是 master + 有已连接输出"的 GPU
    let mut picked = None;
    let mut ids: Vec<u64> = manager.devices.keys().copied().collect();
    ids.sort_unstable();
    for id in &ids {
        let Some(gpu) = manager.devices.get(id) else { continue };
        let has_output = gpu
            .outputs
            .iter()
            .any(|output| output.connected && output.crtc_handle.is_some() && output.mode.is_some());
        if gpu.master && gpu.drm.is_some() && has_output {
            picked = Some(*id);
            break;
        }
    }

    let Some(id) = picked else {
        log.line("FAIL no GPU ready for takeover. Details:");
        for id in &ids {
            let Some(gpu) = manager.devices.get(id) else { continue };
            let connected = gpu.outputs.iter().filter(|output| output.connected).count();
            let via = if gpu.via_session { "libseat" } else { "direct" };
            log.line(format!(
                "  GPU {id}: via={via} master={} drm_device={} connected_outputs={connected}",
                gpu.master,
                gpu.drm.is_some()
            ));
            for note in &gpu.notes {
                log.line(format!("    note: {note}"));
            }
        }
        if ids.is_empty() {
            log.line("  (no GPU could be opened at all)");
        }
        log.line("");
        log.line("  hint 1: run on your own VT (Ctrl+Alt+F3, log in) - not inside the desktop");
        log.line("  hint 2: do NOT use sudo - logind gives the device to the session, not to root");
        log.line("  hint 3: if master=false everywhere, X may still hold it; switch VT and retry");
        if !manager.session.is_active() {
            log.line("  hint 4: libseat never activated this seat (session active=false), so it");
            log.line("          never called drmSetMaster for us. Try: loginctl show-session");
            log.line("          $XDG_SESSION_ID -p Active -p Type, and re-login on the VT.");
        }
        return Ok(());
    };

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
    let via = if gpu.via_session { "libseat" } else { "direct" };
    log.line(format!("OK   device: {via} fd, master={}", gpu.master));
    log.line(format!(
        "OK   output: {} crtc={crtc:?} mode={}x{}@{}",
        output.connector,
        width,
        height,
        mode.vrefresh()
    ));

    // 先把 DrmDevice 取出来（它和 gpu 的其他字段要同时可变借用），结束时放回去，
    // 好让它的 Drop 恢复 CRTC 状态
    let mut drm_device = gpu.drm.take().ok_or("GPU 没有 DrmDevice（会话没授权？）")?;
    let surface = drm_device
        .create_surface(crtc, mode, &[output.connector_handle])
        .map_err(|err| format!("create_surface 失败：{err}"))?;
    log.line(format!("OK   DrmSurface created (plane {:?})", surface.plane()));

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
                log.line(format!("FAIL render to dmabuf: {err}"));
                break;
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
                log.line(format!("FAIL framebuffer_from_dmabuf: {err}"));
                break;
            }
        };

        let plane = smithay::backend::drm::PlaneState {
            handle: surface.plane(),
            config: Some(smithay::backend::drm::PlaneConfig {
                src: smithay::utils::Rectangle::from_size(smithay::utils::Size::<
                    f64,
                    smithay::utils::Buffer,
                >::from((f64::from(width), f64::from(height)))),
                dst: smithay::utils::Rectangle::from_size(smithay::utils::Size::<
                    i32,
                    smithay::utils::Physical,
                >::from((i32::from(width), i32::from(height)))),
                transform: smithay::utils::Transform::Normal,
                alpha: 1.0,
                damage_clips: None,
                fb: *framebuffer.as_ref(),
                fence: None,
            }),
        };

        let step = if flipped_once { "page_flip" } else { "modeset+commit" };
        let result = if flipped_once {
            surface.page_flip([plane], true)
        } else {
            surface.commit([plane], true)
        };
        match result {
            Ok(()) => {
                log.line(format!("OK   {step} {name} ({width}x{height})"));
                flipped_once = true;
            }
            Err(err) => {
                log.line(format!("FAIL {step} {name}: {err}"));
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
    }

    // 放回去：DrmDevice 的 Drop 会把 CRTC 恢复到我们接管之前的状态
    gpu.drm = Some(drm_device);

    log.line("");
    log.line("Done. Press Ctrl+Alt+F2 to go back to the desktop.");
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
        // **关键**：每帧都是新的 EGLSurface，必须先把它设成 context 的当前 draw surface，
        // 否则 `swap_buffers` 会报 `EGL_BAD_SURFACE ... is not current draw surface`
        // （我们用"每帧新建一块 gbm_surface"来避开释放时序，代价就是要自己切 current）。
        // SAFETY: 主线程独占这个 context
        unsafe {
            gpu.renderer
                .egl_context()
                .make_current_with_surface(&egl_surface)
                .map_err(|err| format!("make_current 失败：{err}"))?;
        }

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
    // `finish()` 里会 `renderer.cleanup()`，它可能把 context 切回"无表面"（surfaceless），
    // 于是 swap 前当前 draw surface 已经不是我们这块了 —— 表现就是第三帧才出现的
    // `EGL_BAD_SURFACE ... is not current draw surface`（前两帧恰好没有待清理资源）。
    // 所以 swap 之前再确认一次。
    // SAFETY: 主线程独占这个 context
    unsafe {
        gpu.renderer
            .egl_context()
            .make_current_with_surface(&egl_surface)
            .map_err(|err| format!("swap 前 make_current 失败：{err}"))?;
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

    let manager = DrmManager::new(seat, OpenMode::SessionThenDirect)?;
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
            "  opened via {} · master={} · EGL/GLES ready · {} dmabuf formats",
            if gpu.via_session { "libseat" } else { "direct fd" },
            gpu.master,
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
