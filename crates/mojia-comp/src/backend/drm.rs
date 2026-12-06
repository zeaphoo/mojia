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

use tracing::{info, warn};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;

use smithay::{
    backend::{
        allocator::gbm::{GbmBuffer, GbmDevice},
        drm::{DrmDevice, DrmDeviceFd, DrmNode},
        egl::{EGLContext, EGLDisplay, EGLSurface},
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
        gbm::{self, AsRaw},
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};

/// 构建标记：改这个字符串就等于给二进制换了版本，避免"到底跑的是不是新二进制"的扯皮。
const BUILD_TAG: &str = "takeover-5 (one gbm_surface + vblank waiting)";

/// dispatch 事件循环，直到 vblank 计数增加或超时。
///
/// 自由函数而不是 `DrmManager` 的方法：调用时 `devices` 正被可变借用（渲染要用
/// `&mut Gpu`），方法调用会再次借 `manager`。
fn wait_vblank(
    event_loop: Option<&mut smithay::reexports::calloop::EventLoop<'static, ()>>,
    counter: &std::cell::Cell<u32>,
    timeout: std::time::Duration,
) -> bool {
    let Some(event_loop) = event_loop else { return false };
    let deadline = std::time::Instant::now() + timeout;
    let start = counter.get();
    while std::time::Instant::now() < deadline {
        if counter.get() > start {
            return true;
        }
        if event_loop.dispatch(Some(std::time::Duration::from_millis(20)), &mut ()).is_err() {
            return false;
        }
    }
    counter.get() > start
}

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
    /// DRM 事件源（vblank 靠它）。必须插进 event loop 并 dispatch。
    pub drm_notifier: Option<smithay::backend::drm::DrmDeviceNotifier>,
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
    /// 连接器报告的**全部**模式（`wlr-output-management` 要把它们列给客户端，
    /// 改分辨率时还得拿回内核的 `Mode` 才能真的 modeset）
    pub all_modes: Vec<Mode>,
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
            .map_err(|err| {
                explain_egl_failure();
                format!("EGLDisplay(GBM) 失败：{err}")
            })?;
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
        .map_err(|err| {
            explain_egl_failure();
            format!("EGLContext 失败：{err}")
        })?;
        let renderer = unsafe { GlesRenderer::new(context) }
            .map_err(|err| {
                explain_egl_failure();
                format!("GlesRenderer 失败：{err}")
            })?;

        let node = DrmNode::from_path(path)
            .map_err(|err| format!("{} 不是 DRM 节点：{err}", path.display()))?;

        // 5) DrmDevice（能改状态的那个）：只有 master 才建，否则它的 Drop 会报权限错误
        let mut drm_notifier = None;
        let mut drm = if master {
            let drm_fd = DrmDeviceFd::new(DeviceFd::from(
                fd.try_clone().map_err(|err| format!("dup 设备 fd 失败：{err}"))?,
            ));
            match DrmDevice::new(drm_fd, false) {
                Ok((device, notifier)) => {
                    drm_notifier = Some(notifier);
                    Some(device)
                }
                Err(err) => {
                    tracing::warn!(%err, "DrmDevice 初始化失败（继续只做查询）");
                    None
                }
            }
        } else {
            None
        };
        let _ = &mut drm;

        Ok(Gpu {
            node,
            path: Some(path.to_path_buf()),
            gbm,
            renderer,
            drm,
            drm_notifier,
            outputs,
            via_session,
            master,
            notes,
        })
    }

    /// 把 DRM 的 vblank 事件源插进会话的事件循环，返回一个计数器。
    ///
    /// 真后端的帧循环就是靠它：等 vblank 而不是 `sleep`。
    pub fn watch_vblanks(
        &mut self,
        gpu_id: u64,
    ) -> Option<std::rc::Rc<std::cell::Cell<u32>>> {
        let counter = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let notify = counter.clone();
        let notifier = self.devices.get_mut(&gpu_id)?.drm_notifier.take()?;
        let loop_handle = self.event_loop.as_ref()?.handle().clone();
        let _token = loop_handle
            .insert_source(notifier, move |event, meta, _| match event {
                smithay::backend::drm::DrmEvent::VBlank(_) => {
                    notify.set(notify.get() + 1);
                    if let Some(meta) = meta {
                        tracing::trace!(sequence = meta.sequence, "vblank");
                    }
                }
                smithay::backend::drm::DrmEvent::Error(err) => {
                    tracing::warn!(%err, "DRM 事件错误");
                }
            })
            .ok()?;
        Some(counter)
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
            all_modes: info.modes().to_vec(),
            // **必须是 `HDMI-A-1` 这种形式**（接口名 + 序号）。
            // 以前用 `format!("{:?}", info.interface())` = `HDMIA`：
            //   - 两块 HDMI 屏会**同名**（多输出直接撞车）
            //   - 和 sysfs / 设置中心里的 `HDMI-A-1` 对不上，于是"每屏配置"
            //     静默不生效（合成器认不出用户配的是哪块屏）
            connector: format!("{}-{}", info.interface().as_str(), info.interface_id()),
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
    log.line(format!(
        "== DRM takeover test v{} (modeset + page flip, needs its own VT) ==",
        env!("CARGO_PKG_VERSION")
    ));
    log.line(format!("   build tag: {}", BUILD_TAG));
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

    // vblank 事件源要在借用 gpu 之前注册；事件循环取出来单独用（避免借用冲突）
    let vblanks = manager.watch_vblanks(id);
    let mut event_loop = manager.event_loop.take();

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

    // 整个测试共用一块 surface（见 FrameSource 的注释）
    let mut source = match FrameSource::new(&mut gpu.renderer, &gpu.gbm, (width, height)) {
        Ok(source) => source,
        Err(err) => {
            log.line(format!("FAIL create frame source: {err}"));
            gpu.drm = Some(drm_device);
            return Ok(());
        }
    };
    // 提前切成 current，错误信息更直接
    // SAFETY: 主线程独占
    unsafe {
        if let Err(err) = gpu.renderer.egl_context().make_current_with_surface(&source.egl_surface) {
            log.line(format!("FAIL make current: {err}"));
            gpu.drm = Some(drm_device);
            return Ok(());
        }
    }
    log.line("OK   frame source ready (one gbm_surface reused)");

    match &vblanks {
        Some(_) => log.line("OK   vblank event source registered (no more sleep)"),
        None => log.line("WARN could not register the vblank event source; falling back to sleep"),
    }

    let mut flipped_once = false;
    for (name, color) in colors {
        let (dmabuf, buffer) = match source.render(gpu, (width, height), color) {
            Ok(result) => result,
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
        // 等这一帧真的上屏：有 vblank 事件源就等事件（真后端的做法），否则退回 sleep
        let waited = match &vblanks {
            Some(counter) => {
                let before = counter.get();
                let got = wait_vblank(
                    event_loop.as_mut(),
                    counter,
                    std::time::Duration::from_millis(500),
                );
                log.line(format!(
                    "     vblank: {} (count {} -> {})",
                    if got { "received" } else { "timeout" },
                    before,
                    counter.get()
                ));
                got
            }
            None => false,
        };
        if !waited {
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        drop(framebuffer);
        drop(dmabuf);
        drop(buffer);
    }

    // 放回去：DrmDevice 的 Drop 会把 CRTC 恢复到我们接管之前的状态
    gpu.drm = Some(drm_device);

    log.line("");
    log.line("Done. Press Ctrl+Alt+F2 to go back to the desktop.");
    Ok(())
}

/// 一块可反复出帧的 surface（**整个测试共用一块**）。
///
/// 之前是"每帧新建一块 gbm_surface + EGLSurface"，第三帧就撞上
/// `EGL_BAD_SURFACE ... is not current draw surface`。改成复用的原因不只是省事：
/// * EGL 的 current surface 在同一个 context 上只应该有一个，反复销毁/重建很容易踩到
///   "已经销毁的 surface 还是 current" 这类状态问题；
/// * 真后端本来也是一输出一块 surface + lock/release 配对。
///
/// 缓冲的回收靠 `GbmBuffer` 的 Drop（gbm crate 在 Drop 里会
/// `gbm_surface_release_buffer`），所以只要把每帧的 `GbmBuffer` 活到翻转之后即可。
struct FrameSource {
    surface: Arc<gbm::Surface<()>>,
    egl_surface: EGLSurface,
    /// 会话被挂起（VT 切走）时停止出帧
    paused: Option<std::rc::Rc<std::cell::Cell<bool>>>,
}

impl FrameSource {
    fn set_paused(&mut self, flag: std::rc::Rc<std::cell::Cell<bool>>) {
        self.paused = Some(flag);
    }

    fn is_paused(&self) -> bool {
        self.paused.as_ref().map(|flag| flag.get()).unwrap_or(false)
    }
}

impl FrameSource {
    fn new(
        renderer: &mut GlesRenderer,
        gbm: &GbmDevice<Arc<OwnedFd>>,
        (width, height): (u16, u16),
    ) -> Result<Self, String> {
        use smithay::backend::egl::{
            ffi, native::EGLNativeSurface, EGLError,
        };

        struct Wrap(Arc<gbm::Surface<()>>);
        unsafe impl EGLNativeSurface for Wrap {
            unsafe fn create(
                &self,
                display: &std::sync::Arc<smithay::backend::egl::display::EGLDisplayHandle>,
                config: ffi::egl::types::EGLConfig,
            ) -> Result<*const std::ffi::c_void, EGLError> {
                let surface = unsafe {
                    ffi::egl::CreatePlatformWindowSurfaceEXT(
                        display.handle,
                        config,
                        self.0.as_raw() as *mut std::ffi::c_void,
                        std::ptr::null(),
                    )
                };
                if surface.is_null() {
                    return Err(EGLError::BadSurface);
                }
                Ok(surface)
            }
        }

        let surface = Arc::new(
            gbm
                .create_surface::<()>(
                    u32::from(width),
                    u32::from(height),
                    gbm::Format::Argb8888,
                    gbm::BufferObjectFlags::RENDERING | gbm::BufferObjectFlags::SCANOUT,
                )
                .map_err(|err| format!("创建 gbm_surface 失败：{err}"))?,
        );

        let egl_context = renderer.egl_context();
        let pixel_format = egl_context.pixel_format().ok_or("EGL context 没有 pixel format")?;
        let config = egl_context.config_id();
        let egl_surface = unsafe {
            EGLSurface::new(egl_context.display(), pixel_format, config, Wrap(surface.clone()))
        }
        .map_err(|err| format!("EGLSurface 失败：{err}"))?;

        Ok(Self { surface, egl_surface, paused: None })
    }

    /// 渲染一帧纯色并把它翻到前缓冲；返回的 `GbmBuffer` 要活到翻转之后。
    fn render(
        &mut self,
        gpu: &mut Gpu,
        (width, height): (u16, u16),
        color: [f32; 4],
    ) -> Result<(smithay::backend::allocator::dmabuf::Dmabuf, GbmBuffer), String> {
        use smithay::{
            backend::{
                allocator::dmabuf::AsDmabuf,
                renderer::{Bind, Color32F, Frame, Renderer},
            },
            utils::{Physical, Rectangle, Size, Transform},
        };

        let size: Size<i32, Physical> = (i32::from(width), i32::from(height)).into();
        {
            // 复用同一块 surface，但 current 仍可能被 `finish()`/cleanup 切走，所以每帧都确认一次
            // SAFETY: 主线程独占这个 context
            unsafe {
                gpu.renderer
                    .egl_context()
                    .make_current_with_surface(&self.egl_surface)
                    .map_err(|err| format!("make_current 失败：{err}"))?;
            }

            let mut target = gpu
                .renderer
                .bind(&mut self.egl_surface)
                .map_err(|err| format!("bind 失败：{err}"))?;
            let mut frame = gpu
                .renderer
                .render(&mut target, size, Transform::Normal)
                .map_err(|err| format!("render 失败：{err}"))?;
            frame
                .clear(Color32F::new(color[0], color[1], color[2], color[3]), &[Rectangle::from_size(size)])
                .map_err(|err| format!("clear 失败：{err}"))?;
            frame
                .finish()
                .map_err(|err| format!("finish 失败：{err}"))?
                .wait()
                .map_err(|err| format!("wait 失败：{err}"))?;
        }

        // swap 之前再确认一次（finish() 里的 cleanup 可能把 current 切成 surfaceless）
        // SAFETY: 同上
        unsafe {
            gpu.renderer
                .egl_context()
                .make_current_with_surface(&self.egl_surface)
                .map_err(|err| format!("swap 前 make_current 失败：{err}"))?;
        }
        self.egl_surface
            .swap_buffers(None)
            .map_err(|err| format!("swap_buffers 失败：{err}"))?;

        // SAFETY: 刚 swap 过；同一时刻只有一块被 lock
        let bo = unsafe { self.surface.lock_front_buffer() }
            .map_err(|err| format!("lock_front_buffer 失败：{err}"))?;
        let buffer = GbmBuffer::from_bo(bo, true);
        let dmabuf = buffer.export().map_err(|err| format!("导出 dmabuf 失败：{err}"))?;
        Ok((dmabuf, buffer))
    }
}

/// `MOJIA_DRM_TRANSFORM`（**用户方向**）：`normal` / `90` / `180` / `270`。
///
/// 内部方向不在这里定：DRM 一定要再复合一层翻转（§56），由 `flip_compose` 负责。
fn user_transform_from_env() -> smithay::utils::Transform {
    use smithay::utils::Transform;
    match std::env::var("MOJIA_DRM_TRANSFORM").as_deref() {
        Ok("90") => Transform::_90,
        Ok("180") => Transform::_180,
        Ok("270") => Transform::_270,
        _ => Transform::Normal,
    }
}

/// `--drm-check`：只报告，不改状态。输出 **ASCII only**（会跑在控制台上）。
pub fn check(seat: &str) -> Result<(), String> {
    println!("== DRM backend self-check (read-only: no modeset, no page flip) ==\n");

    let manager = DrmManager::new(seat, OpenMode::SessionThenDirect)?;
    println!("OK   libseat session ready (seat = {seat})");
    println!("     session active = {}", manager.session.is_active());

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
    // 现在哪块驱动占着显卡：nouveau 占着的话 nvidia 的 EGL/GPU 都用不了
    for driver in ["nvidia", "nouveau", "amdgpu", "i915"] {
        if gpu_bound_to(driver) {
            println!("GPU driver: {driver}");
        }
    }
    println!("Note: crtc=- is expected without DRM master.");
    println!("Next step: mojia-comp --drm-takeover (on your own VT) to modeset + page flip.");
    Ok(())
}


/// EGL 初始化失败时，顺手解释一下最常见的原因。
///
/// 现场见过的一种：**显卡驱动升级后没重启** —— 内核里跑的是旧模块，磁盘上是新库，
/// 于是新进程的 `eglQueryDevicesEXT` 报 `BAD_ALLOC`，glvnd 退回 Mesa，Mesa 又报
/// `DRI2: gbm device using incorrect/incompatible backend`。这三条错误放在一起
/// 极难看出根因，所以这里直接读版本对一遍。
/// GPU 是不是被别的驱动（nouveau）占着？
///
/// 现场见过：驱动升级后重启，`nouveau` 先把显卡抢走，nvidia 模块虽然加载成功但
/// 探测不到设备（`NVRM: GPU ... is already bound to nouveau`），于是 `nvidia-smi`
/// 和 nvidia 的 EGL 全都不可用。
fn gpu_bound_to(driver: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/bus/pci/devices") else {
        return false;
    };
    entries
        .filter_map(|entry| entry.ok())
        .any(|entry| {
            let path = entry.path().join("driver");
            std::fs::read_link(&path)
                .map(|target| target.ends_with(driver))
                .unwrap_or(false)
                && entry.path().join("drm").exists()
        })
}

fn explain_egl_failure() {
    if gpu_bound_to("nouveau") {
        tracing::error!(
            "EGL 初始化失败：**GPU 被 nouveau 占用**了（nvidia 模块抢不到设备，\
             所以 nvidia-smi 也会报 couldn't communicate with the NVIDIA driver）。\
             处理：blacklist nouveau（/etc/modprobe.d/blacklist-nouveau.conf 里写 \
             `blacklist nouveau` + `options nouveau modeset=0`）→ \
             sudo update-initramfs -u → 重启。"
        );
    }
    let running = std::fs::read_to_string("/sys/module/nvidia/version")
        .ok()
        .map(|value| value.trim().to_string());
    let on_disk = std::fs::read_dir("/usr/lib/x86_64-linux-gnu")
        .ok()
        .and_then(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .find_map(|name| {
                    name.strip_prefix("libnvidia-glcore.so.")
                        .map(str::to_string)
                })
        });
    match (running.as_deref(), on_disk.as_deref()) {
        (Some(running), Some(on_disk)) if !on_disk.starts_with(running) => {
            tracing::error!(
                running_module = running,
                userspace_libs = on_disk,
                "EGL 初始化失败的根因很可能是**显卡驱动升级后没重启**：\
                 内核里的 nvidia 模块是 {running}，磁盘上的库是 {on_disk}。\
                 新进程加载新库会和旧模块版本不匹配（nvidia-smi 也会报 \
                 driver/library version mismatch），EGL 于是退到 Mesa 再失败。\
                 重启一次即可（重启后 /sys/module/nvidia/version 应该等于库版本）。"
            );
        }
        (Some(running), Some(on_disk)) => {
            tracing::error!(
                module = running,
                libs = on_disk,
                "EGL 初始化失败（驱动版本一致，可能是别的 EGL/会话问题：\
                 检查 nvidia-smi、/dev/dri 权限、以及是否已有进程占着 GPU）"
            );
        }
        _ => {}
    }
}

// ===========================================================================
// 第三阶段：把 DRM 接进合成器本体（`mojia-comp --drm`）
// ===========================================================================

const CLEAR_COLOR: [f32; 4] = [0.055, 0.059, 0.078, 1.0];

/// 窗口自检时临时收集的字段（`WindowEntry` 不是 Clone，避免整段借用冲突）
/// 每 60 帧汇总一次的性能数字（看"为什么只有 30fps"靠它）。
#[derive(Default)]
struct FrameStats {
    render_us: u128,
    swap_us: u128,
    flip_us: u128,
    damage_area: i64,
    /// 两帧之间的时间（从上一帧提交算起）
    interval_ms: u128,
    /// 这一批帧的 buffer age 合计（`age=0` 的帧也算 0）
    age_total: u128,
    last_commit: Option<std::time::Instant>,
    frames: u64,
    /// vblank 事件间隔（看"帧率上不去"是不是等 vblank 等的）
    vblank_ms: u128,
    vblanks: u64,
}

struct WindowAudit {
    id: u64,
    window: smithay::desktop::Window,
    app_id: String,
    workspace: usize,
    minimized: bool,
    rect: mojia_geom::Rect,
}

/// 直接改 CRTC 的 gamma 查找表 —— 夜灯的正解。
///
/// 为什么不用"叠加一层暖色"：叠加会抬亮黑位、压低对比度，色温越低越糊。
/// gamma 表只改通道增益，黑还是黑。这需要 DRM master（`drmModeCrtcSetGamma`
/// 属于 master 才能改的状态），所以只有 DRM 后端 + 拿到 CRTC 时才有。
struct GammaController {
    card: GammaCard,
    crtc: smithay::reexports::drm::control::crtc::Handle,
    /// 显卡报告的 LUT 长度（`get_crtc().gamma_length`）
    size: usize,
    /// 上一次成功写入的色温（避免每帧重复 ioctl）
    applied: Option<u32>,
}

/// `drm` crate 要求调用方自己实现 `Device`（它只提供 trait）。
struct GammaCard(smithay::backend::drm::DrmDeviceFd);

impl std::os::unix::io::AsFd for GammaCard {
    fn as_fd(&self) -> std::os::unix::io::BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl smithay::reexports::drm::Device for GammaCard {}
impl smithay::reexports::drm::control::Device for GammaCard {}

impl GammaController {
    fn new(
        fd: smithay::backend::drm::DrmDeviceFd,
        crtc: smithay::reexports::drm::control::crtc::Handle,
    ) -> Result<Self, String> {
        use smithay::reexports::drm::control::Device as _;
        let card = GammaCard(fd);
        let info = card
            .get_crtc(crtc)
            .map_err(|err| format!("读 CRTC 失败：{err}"))?;
        let size = info.gamma_length() as usize;
        if size == 0 {
            return Err("这块 CRTC 没有 gamma 通道".into());
        }
        Ok(Self {
            card,
            crtc,
            size,
            applied: None,
        })
    }

    /// 写入色温对应的 LUT；色温 0 / >=6500 时写恒等曲线（等于关掉）。
    fn apply(&mut self, temperature: u32) -> Result<(), String> {
        use smithay::reexports::drm::control::Device as _;
        if self.applied == Some(temperature) {
            return Ok(());
        }
        let ramp = mojia_wm::night_light::gamma_ramp(temperature, self.size).unwrap_or_else(|| {
            // 恒等曲线：不改变画面
            (0..self.size)
                .map(|index| {
                    let value = ((index as f32 / (self.size - 1).max(1) as f32)
                        * f32::from(u16::MAX))
                    .round() as u16;
                    [value, value, value]
                })
                .collect()
        });
        let red: Vec<u16> = ramp.iter().map(|entry| entry[0]).collect();
        let green: Vec<u16> = ramp.iter().map(|entry| entry[1]).collect();
        let blue: Vec<u16> = ramp.iter().map(|entry| entry[2]).collect();
        self.card
            .set_gamma(self.crtc, &red, &green, &blue)
            .map_err(|err| format!("设置 gamma 失败：{err}"))?;
        self.applied = Some(temperature);
        Ok(())
    }
}

/// 写 connector 的 `DPMS` 属性（= 真熄屏）。
///
/// ## 为什么自己写、不用 smithay
///
/// `DrmSurface` 把 CRTC/plane 包得很好，但**没有** DPMS 的接口（wlroots 有
/// `wlr_output_set_dpms`）。我们走的是 legacy 提交路径（`drmModeSetCrtc`），
/// 所以用同样是 legacy 的 `drmModeConnectorSetProperty` 改 `DPMS` 属性，
/// 两边语义一致。
///
/// 属性名和取值都不是猜的：从内核报的 connector 属性表里按名字找 `DPMS`，
/// 再按枚举名找 `On` / `Off` —— 不同驱动给的原始数值不一定一样。
fn set_connector_dpms(
    card: &Card,
    connector: ConnectorHandle,
    on: bool,
) -> Result<(), String> {
    use smithay::reexports::drm::control::{property, Device as _};

    let props = card
        .get_properties(connector)
        .map_err(|err| format!("读 connector 属性失败：{err}"))?;
    let wanted = if on { "On" } else { "Off" };
    for (handle, _value) in props.iter() {
        let info = card
            .get_property(*handle)
            .map_err(|err| format!("读属性 {handle:?} 失败：{err}"))?;
        if info.name().to_bytes() != b"DPMS" {
            continue;
        }
        let property::ValueType::Enum(values) = info.value_type() else {
            return Err("DPMS 不是枚举属性（内核给的类型不对？）".into());
        };
        let (raws, names) = values.values();
        for (raw, value) in raws.iter().zip(names.iter()) {
            if value.name().to_bytes() == wanted.as_bytes() {
                card.set_property(connector, *handle, *raw)
                    .map_err(|err| format!("写 DPMS={wanted} 失败：{err}"))?;
                return Ok(());
            }
        }
        return Err(format!("DPMS 属性里没有取值 {wanted}"));
    }
    Err("这个 connector 没有 DPMS 属性".into())
}

/// 一个**正在被合成**的输出（一个 connector + 一个 CRTC + 一块 gbm_surface）。
///
/// 拆出来是为了热插拔：显示器拔掉时把整个 `DrmOutput` drop 掉即可，
/// 不用在半死不活的状态里逐个字段复位。
struct DrmOutput {
    surface: smithay::backend::drm::DrmSurface,
    source: FrameSource,
    output: smithay::output::Output,
    /// connector 名（`HDMI-A-1`），拔插时用它和 sysfs 对账
    connector: String,
    /// 内核里这个连接器的 handle：写 `DPMS` 属性要用（`DrmSurface` 没暴露 DPMS）
    connector_handle: ConnectorHandle,
    /// 这块屏现在是熄屏状态（DPMS off）。熄屏期间不渲染、不提交 flip。
    dpms_off: bool,
    size: (u16, u16),
    damage: smithay::backend::renderer::damage::OutputDamageTracker,
    /// 是否已经做过 modeset（之后一律 page_flip）
    flipped: bool,
    /// 已提交的帧数（每 60 帧打一条 info）
    frames: u64,
    /// 渲染尝试次数（含被 `pending_flip` 挡掉的）：快照用它算帧号
    renders: u64,
    /// 每 60 帧汇总一次的性能数字
    stats: FrameStats,
    /// 上一次页翻转还没完成（KMS 一次只能有一个 in-flight flip）
    pending_flip: bool,
    /// 上一个 vblank 事件的时刻
    last_vblank: Option<std::time::Instant>,
    /// 上一次打"帧循环在跑"的时刻（每 5 秒至少一条，见 `render_output`）
    last_report: Option<std::time::Instant>,
    /// 上一次翻转用到的资源（必须活到下一次提交，见字段注释里的踩坑记录）
    held: Option<(
        smithay::backend::drm::gbm::GbmFramebuffer,
        GbmBuffer,
        smithay::backend::allocator::dmabuf::Dmabuf,
    )>,
}

impl DrmOutput {
    fn size_i32(&self) -> (i32, i32) {
        (i32::from(self.size.0), i32::from(self.size.1))
    }
}

/// 合成器本体（一台 GPU 一个）。
///
/// 支持**多输出扩展桌面**（不是镜像）：每块屏一个 `DrmOutput`、各自一块
/// gbm_surface、各自的 damage tracker 与页翻转。"窗口属于哪个输出"由
/// `mojia_wm` 的 `output_area_for()` 决定（交集面积最大的那块屏）。
struct DrmRuntime {
    renderer: GlesRenderer,
    gbm: GbmDevice<Arc<OwnedFd>>,
    drm: smithay::backend::drm::DrmDevice,
    /// 只用来读 connector 列表（热插拔对账）
    control_fd: Arc<OwnedFd>,
    /// 正在被合成的输出（**可以有多块屏**：扩展桌面，不是镜像）。
    ///
    /// 拔掉显示器就从这里摘掉一个，插上就 push 一个；一块都没有时是空 vec
    /// （不是 `None` —— 早期版本用 `Option`，多输出的第一个坑就是这个类型）。
    outputs: Vec<DrmOutput>,
    /// damage 跟踪用的 buffer age（0 = 每帧整屏重绘）
    damage_age: usize,
    /// 上一次报错的时间（同一类错误 2 秒内只打一次）
    last_error_at: std::time::Instant,
    /// 夜灯的 gamma 通道（None = 拿不到，退回"叠加暖色"的近似）
    gamma: Option<GammaController>,
    /// 上一帧画了多少个光标元素（0 = 光标没画出来）
    last_cursor_elements: usize,
    /// 已经渲染过内容的窗口 id（用来发现"窗口在，但屏幕上从未出现过"）
    rendered_windows: std::collections::HashSet<u64>,
    /// 上一次做"窗口自检"的帧号
    last_window_audit: u64,
    /// 帧计数（跨输出，只用于"窗口自检"和快照节流）
    frames_total: u64,
    /// 会话挂起标记（VT 切走）。改分辨率时要重建 `FrameSource`，得把它接回去
    paused: Option<std::rc::Rc<std::cell::Cell<bool>>>,
}

impl DrmRuntime {
    /// 建一个输出（modeset + 一块 gbm_surface + 一个 Wayland output）。
    ///
    /// 热插拔和首次启动走**同一段代码** —— 不然"插上来的显示器"和"开机就有的
    /// 显示器"行为会分叉，而且热插拔那条路永远没人测。
    fn attach_output(
        &mut self,
        state: &mut crate::state::Mojia,
        info: &OutputInfo,
        paused: std::rc::Rc<std::cell::Cell<bool>>,
    ) -> Result<(), String> {
        use smithay::output::{
            Mode as OutputMode, Output, PhysicalProperties, Scale as OutputScale, Subpixel,
        };

        let crtc = info.crtc_handle.ok_or("没有 CRTC")?;
        let mode = info.mode.ok_or("没有模式")?;
        let (width, height) = mode.size();

        let surface = self
            .drm
            .create_surface(crtc, mode, &[info.connector_handle])
            .map_err(|err| format!("create_surface 失败：{err}"))?;

        // 输出放在 `space` 的哪里：**排在最右边**（扩展桌面）。
        //
        // 以前是固定 (0,0)，第二块屏就变成镜像 —— 两块屏叠在一起显示同一幅画面。
        // 现在按"已有输出的最右边缘"往后排：插上第二块屏 = 桌面变宽。
        // 想改排列顺序/位置，用 `wlr-randr`（`zwlr_output_manager_v1` 支持 set_position）。
        let position = self
            .outputs
            .iter()
            .filter_map(|out| {
                let geo = state.space.output_geometry(&out.output)?;
                Some((geo.loc.x + geo.size.w, geo.loc.y))
            })
            .max_by_key(|(x, _)| *x)
            .unwrap_or((0, 0));

        let output_mode = OutputMode {
            size: smithay::utils::Size::from((i32::from(width), i32::from(height))),
            refresh: i32::try_from(mode.vrefresh() * 1000).unwrap_or(60_000),
        };
        let output = Output::new(
            format!("mojia-drm-{}", info.connector),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Mojia".into(),
                model: info.connector.clone(),
            },
        );
        output.create_global::<crate::state::Mojia>(&state.display_handle);
        // **实测结论**：DRM 后端必须带一层翻转（Normal 会上下颠倒，见 §56）。
        // `MOJIA_DRM_TRANSFORM` 现在表示**用户方向**（`normal` / `90` / `180` / `270`），
        // 内部方向由 `flip_compose` 算出来。默认 normal = 内部 Flipped180，和以前一致。
        let transform = crate::backend::flip_compose(user_transform_from_env());
        output.change_current_state(
            Some(output_mode),
            Some(transform),
            Some(OutputScale::Fractional(1.0)),
            Some(position.into()),
        );
        // 连接器报告的**所有**模式都挂上去：`wlr-output-management` 要把它们列给
        // 客户端（`wlr-randr` 打出来的就是这张表），改分辨率时再从里面挑一个。
        for kms in &info.all_modes {
            let (mode_w, mode_h) = kms.size();
            output.add_mode(OutputMode {
                size: (i32::from(mode_w), i32::from(mode_h)).into(),
                refresh: i32::try_from(kms.vrefresh() * 1000).unwrap_or(60_000),
            });
        }
        output.set_preferred(output_mode);
        state.space.map_output(&output, position);

        let mut source = FrameSource::new(&mut self.renderer, &self.gbm, (width, height))?;
        // 存一份挂起标记：改分辨率时 `FrameSource` 要重建，得把它接回去
        self.paused = Some(paused.clone());
        source.set_paused(paused);
        let damage =
            smithay::backend::renderer::damage::OutputDamageTracker::from_output(&output);

        info!(
            connector = %info.connector,
            width,
            height,
            refresh = mode.vrefresh(),
            "输出已接管并映射到 space"
        );

        // 已经有一块屏在跑时，把**新**屏报清楚位置（排查"窗口跑到屏幕外"很有用）
        let total: i32 = self
            .outputs
            .iter()
            .filter_map(|out| state.space.output_geometry(&out.output))
            .map(|geo| geo.size.w)
            .sum();
        self.outputs.push(DrmOutput {
            surface,
            source,
            output,
            connector: info.connector.clone(),
            connector_handle: info.connector_handle,
            dpms_off: false,
            size: (width, height),
            damage,
            flipped: false,
            frames: 0,
            renders: 0,
            stats: FrameStats::default(),
            pending_flip: false,
            last_vblank: None,
            last_report: None,
            held: None,
        });
        if !self.outputs.is_empty() {
            info!(
                outputs = self.outputs.len(),
                position_x = position.0,
                desktop_width = total + i32::from(width),
                "多输出：桌面已加宽"
            );
        }
        Ok(())
    }

    /// 摘掉一个输出（显示器拔了 / VT 不再给我们这个 CRTC）。
    fn detach_output(&mut self, state: &mut crate::state::Mojia, connector: &str, why: &str) {
        let Some(index) = self.outputs.iter().position(|out| out.connector == connector) else {
            return;
        };
        let out = self.outputs.remove(index);
        warn!(
            connector = %out.connector,
            reason = why,
            remaining = self.outputs.len(),
            "输出已摘除"
        );
        state.space.unmap_output(&out.output);
        state.mark_dirty();
    }

    /// 和 sysfs 对账：当前输出还在不在？没有输出时要不要接一个新的上来？
    ///
    /// 触发点：udev 的 `Changed`（插拔线）/ `Added`（GPU 上电）事件。
    fn refresh_outputs(
        &mut self,
        state: &mut crate::state::Mojia,
        paused: std::rc::Rc<std::cell::Cell<bool>>,
    ) {
        let fd = self.control_fd.try_clone().map(Card);
        let Ok(card) = fd else {
            warn!("热插拔对账：dup fd 失败");
            return;
        };
        let connectors = read_outputs(&card);

        let usable = |info: &OutputInfo| {
            info.connected && info.crtc_handle.is_some() && info.mode.is_some()
        };

        // 1) 已经接上的输出还有没有活着？逐块检查（多屏时可能只拔了一块）
        let attached: Vec<String> = self.outputs.iter().map(|out| out.connector.clone()).collect();
        for connector in attached {
            let alive = connectors
                .iter()
                .any(|info| info.connector == connector && usable(info));
            if !alive {
                self.detach_output(state, &connector, "connector 断开");
            }
        }

        // 2) 还没接上的连接器逐个接（**不再只接一个**：两块屏都要接管）
        let mut attached_now: Vec<String> =
            self.outputs.iter().map(|out| out.connector.clone()).collect();
        for info in connectors.iter().filter(|info| usable(info)) {
            if attached_now.iter().any(|name| name == &info.connector) {
                continue;
            }
            match self.attach_output(state, info, paused.clone()) {
                Ok(()) => {
                    info!(connector = %info.connector, outputs = self.outputs.len(), "热插拔：接上新输出");
                    attached_now.push(info.connector.clone());
                }
                Err(err) => {
                    tracing::error!(connector = %info.connector, %err, "热插拔：接管输出失败")
                }
            }
        }
        if self.outputs.is_empty() {
            info!("热插拔：当前没有可用输出（等显示器插上）");
        }

        // 3) 工作区几何变了（多了一块屏）：吸附/最大化窗口要按各屏重算
        state.refresh_work_area();
        state.mark_dirty();

        // 绑定着 wlr-output-management 的客户端（wdisplays / 设置中心）要跟着变：
        // 拔掉的头发 `finished`，新插上的建头，然后发新 serial
        crate::handlers::output_management::sync_managers(state);
    }

    /// 窗口自检：每 10 秒报一次"哪些窗口还没出现在屏幕上"，并附上判定所需的字段。
    ///
    /// 为什么需要：DRM 上出现过"客户端连着、wm 里也有窗口，但屏幕上只有一个点"。
    /// 从外面看不出来是没 buffer、没 configure，还是被工作区逻辑 unmap 掉了——
    /// 这三种情况在这一条日志里可以直接区分。
    fn audit_windows(&mut self, state: &mut crate::state::Mojia) {
        if self.last_window_audit != 0 && self.frames_total - self.last_window_audit < 600 {
            return;
        }
        self.last_window_audit = self.frames_total;
        tracing::debug!(
            space_elements = state.space.elements().count(),
            wm_windows = state.windows.len(),
            rendered = self.rendered_windows.len(),
            "窗口自检：计数"
        );

        // 只取需要的字段，避免借用冲突（WindowEntry 不是 Clone）
        let windows: Vec<_> = state
            .windows
            .iter()
            .map(|entry| {
                (
                    entry.id,
                    entry.window.clone(),
                    entry.app_id.clone(),
                    entry.managed.workspace,
                    entry.managed.minimized,
                    entry.managed.rect,
                )
            })
            .collect();

        for (id, window, app_id, workspace, minimized, rect) in windows {
            let entry = WindowAudit {
                id,
                window,
                app_id,
                workspace,
                minimized,
                rect,
            };
            let geometry = entry.window.geometry();
            let mapped = state.space.element_location(&entry.window).is_some();
            let component = state.is_component(&entry.window);
            if self.rendered_windows.contains(&id) || component {
                continue;
            }
            // 客户端是否已经拿到"有尺寸的 configure"（否则它会一直等，永远是 1x1）
            let configured = entry
                .window
                .toplevel()
                .and_then(|toplevel| toplevel.current_state().size)
                .map(|size| size.w > 1 && size.h > 1)
                .unwrap_or(false);
            tracing::warn!(
                id = entry.id,
                app_id = %entry.app_id,
                workspace = entry.workspace,
                minimized = entry.minimized,
                mapped,
                client = ?(geometry.size.w, geometry.size.h),
                rect = %entry.rect,
                configured,
                in_space = state.space.element_location(&entry.window).is_some(),
                known_to_wm = state.id_of(&entry.window).is_some(),
                "窗口还没出现在屏幕上"
            );
        }
    }

    /// 快照（实现在 `backend::snapshot_frame`，nested 后端共用同一份）。
    /// 截图/快照之前：把 EGL context 切到我们这块 surface。
    ///
    /// 离屏渲染（创建纹理 / 上传 / 读回）都要求 current context 是我们自己的 ——
    /// 上一帧 `finish()` 的 cleanup 会切成 surfaceless（§42/§43）。
    fn prepare_capture_context(&mut self) -> Result<(), String> {
        self.prepare_capture_context_for(0)
    }

    /// 把 EGL context 切到第 `index` 块屏的 surface 上（离屏渲染之前必须做）。
    fn prepare_capture_context_for(&mut self, index: usize) -> Result<(), String> {
        let Some(out) = self.outputs.get(index) else {
            return Err("没有输出（显示器拔了？）".into());
        };
        // SAFETY: 主线程独占这个 context
        unsafe {
            self.renderer
                .egl_context()
                .make_current_with_surface(&out.source.egl_surface)
                .map_err(|err| format!("make_current 失败：{err}"))?;
        }
        Ok(())
    }

    fn snapshot(
        &mut self,
        state: &mut crate::state::Mojia,
        path: &std::path::Path,
    ) -> Result<(), String> {
        self.prepare_capture_context()?;
        let Some(out) = self.outputs.first() else {
            return Err("没有输出（显示器拔了？）".into());
        };
        let output = out.output.clone();
        let size = out.size_i32();
        crate::backend::snapshot_frame(&mut self.renderer, state, &output, size, path)
    }

    /// 熄屏 / 亮屏：逐块屏写 `DPMS` 属性。
    ///
    /// 熄屏期间这块屏不再渲染、不再提交 flip（省电，也避免和 DPMS 抢 CRTC）。
    /// 亮屏时把 `flipped` 清掉 —— 下一帧走完整的 modeset 而不是 page_flip，
    /// 因为熄屏后 CRTC 状态已经被动过了。
    fn set_dpms(&mut self, on: bool) {
        let card = match self.control_fd.try_clone().map(Card) {
            Ok(card) => card,
            Err(err) => {
                tracing::warn!(%err, "熄屏：dup fd 失败");
                return;
            }
        };
        for out in self.outputs.iter_mut() {
            if out.dpms_off == !on {
                continue;
            }
            match set_connector_dpms(&card, out.connector_handle, on) {
                Ok(()) => {
                    out.dpms_off = !on;
                    if on {
                        // 亮回来：下一帧必须重新 modeset（CRTC 状态被动过）
                        out.flipped = false;
                        out.pending_flip = false;
                        out.held = None;
                    }
                    tracing::info!(
                        connector = %out.connector,
                        on,
                        "DPMS 已切换"
                    );
                }
                Err(err) => {
                    // 写不了就明确说清：屏幕会保持原状（不是"关了但其实没关"）
                    tracing::warn!(
                        connector = %out.connector,
                        %err,
                        "DPMS 切换失败，屏幕保持原状"
                    );
                }
            }
        }
    }

    /// 应用一批输出配置改动（`wlr-output-management` 的 `apply`）。
    ///
    /// 这里是我们**唯一**会真的动 KMS 模式的地方：
    ///
    /// - 分辨率/刷新率：`DrmSurface::use_mode` + 重建 `FrameSource`（gbm_surface 的
    ///   尺寸是建的时候定的，换模式必须换一块）+ 重建 `OutputDamageTracker`
    /// - 位置/变换/缩放：只改 `Output` 的元数据 + `space.map_output`，
    ///   下一个 `commit_pending` 生效
    ///
    /// 为什么把 `out` 从 `self.output` 里**取出来再放回去**：改模式要同时用
    /// `self.renderer`（可变）和 `out`（可变），留在 `Option` 里就没法同时借。
    /// 出错也必须放回去 —— 否则一次失败就把输出弄丢了。
    fn apply_output_changes(
        &mut self,
        state: &mut crate::state::Mojia,
        changes: &[crate::backend::OutputChange],
    ) -> Result<(), String> {
        let card = self
            .control_fd
            .try_clone()
            .map(Card)
            .map_err(|err| format!("dup fd 失败：{err}"))?;
        let connectors = read_outputs(&card);

        if self.outputs.is_empty() {
            return Err("没有输出（显示器拔了？）".into());
        }

        // 逐块屏处理：每块都**先取出、改完再放回**（改模式要同时借 renderer）
        let mut errors: Vec<String> = Vec::new();
        for index in 0..self.outputs.len() {
            let mut out = self.outputs.remove(index);
            let result = self.apply_to_output(state, &mut out, changes, &connectors);
            let connector = out.connector.clone();
            self.outputs.insert(index, out);
            if let Err(err) = result {
                // 别人家屏的改动不该让"我们这块"也失败：记下来继续处理剩下的
                if err.starts_with("没有这个名字的输出") {
                    continue;
                }
                errors.push(format!("{connector}: {err}"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn apply_to_output(
        &mut self,
        state: &mut crate::state::Mojia,
        out: &mut DrmOutput,
        changes: &[crate::backend::OutputChange],
        connectors: &[OutputInfo],
    ) -> Result<(), String> {
        use smithay::output::{Mode as OutputMode, Scale as OutputScale};

        // 只挑**点名这块屏**的改动；别的屏的由别人处理。
        // （`output_name` 是 `Output::name()`，先精确比，再按连接器后缀比 —— 客户端
        //  从 `zwlr_output_head_v1.name` 拿到的是连接器名，和 `Output::name()`
        //  差一个 `mojia-drm-` 前缀。）
        let mine = out.output.name();
        let my_connector = out.connector.clone();
        for change in changes.iter().filter(|change| {
            change.output_name == mine
                || change.output_name == my_connector
                || mine.ends_with(&format!("-{}", change.output_name))
        }) {
            if !change.enabled {
                return Err("拒绝关掉唯一的输出（会黑屏且无法用键盘恢复）".into());
            }
            let connector = out.connector.clone();
            let info = connectors
                .iter()
                .find(|item| item.connector == connector)
                .ok_or_else(|| format!("sysfs 里找不到连接器 {connector}"))?;

            // 1) 分辨率 / 刷新率：真 modeset
            if let Some(requested) = change.mode {
                let kms = info
                    .all_modes
                    .iter()
                    .copied()
                    .find(|kms| {
                        let (w, h) = kms.size();
                        i32::from(w) == requested.size.w
                            && i32::from(h) == requested.size.h
                            && (requested.refresh <= 0
                                || i32::try_from(kms.vrefresh() * 1000).ok()
                                    == Some(requested.refresh))
                    })
                    .ok_or_else(|| {
                        format!(
                            "{}x{}@{} 不在 {connector} 的模式列表里",
                            requested.size.w, requested.size.h, requested.refresh
                        )
                    })?;
                if kms != out.surface.current_mode() {
                    out.surface
                        .use_mode(kms)
                        .map_err(|err| format!("use_mode 失败：{err}"))?;
                    let (width, height) = kms.size();
                    let mode = OutputMode {
                        size: (i32::from(width), i32::from(height)).into(),
                        refresh: i32::try_from(kms.vrefresh() * 1000).unwrap_or(60_000),
                    };
                    out.output.change_current_state(Some(mode), None, None, None);
                    out.size = (width, height);
                    let mut source =
                        FrameSource::new(&mut self.renderer, &self.gbm, (width, height))?;
                    if let Some(flag) = self.paused.clone() {
                        source.set_paused(flag);
                    }
                    out.source = source;
                    out.damage =
                        smithay::backend::renderer::damage::OutputDamageTracker::from_output(
                            &out.output,
                        );
                    // 新尺寸 = 新 buffer 池，上一帧持有的那些都得放掉
                    out.flipped = false;
                    out.pending_flip = false;
                    out.held = None;
                    self.rendered_windows.clear();
                    info!(
                        connector = %connector,
                        width,
                        height,
                        refresh = kms.vrefresh(),
                        "输出模式已切换（use_mode + 重建 gbm_surface）"
                    );
                }
            }

            // 2) 位置 / 变换 / 缩放
            if change.position.is_some() || change.transform.is_some() || change.scale.is_some() {
                let location = out.output.current_location();
                let position = change.position.unwrap_or((location.x, location.y));
                // 客户端/设置给的是**用户方向**，这里换算成内部方向（带翻转补偿）
                let transform = crate::backend::flip_compose(
                    change
                        .transform
                        .unwrap_or_else(|| crate::backend::flip_compose(out.output.current_transform())),
                );
                let scale = change
                    .scale
                    .map(OutputScale::Fractional)
                    .unwrap_or_else(|| out.output.current_scale());
                out.output.change_current_state(
                    None,
                    Some(transform),
                    Some(scale),
                    Some(position.into()),
                );
                out.damage = smithay::backend::renderer::damage::OutputDamageTracker::from_output(
                    &out.output,
                );
                state.space.map_output(&out.output, position);
            }
        }

        // 工作区（面板/Dock 的独占区）和窗口吸附都跟着新几何走
        state.refresh_work_area();
        state.mark_dirty();
        Ok(())
    }
}

impl DrmRuntime {
    /// 渲染一帧并把它翻上屏。
    fn render(&mut self, state: &mut crate::state::Mojia) -> Result<(), String> {
        // 一块屏都没有（显示器全拔了）就什么都不画
        if self.outputs.is_empty() {
            return Ok(());
        }

        self.frames_total += 1;
        // 窗口自检（周期性）放在拿 `out` 之前：它要 &mut self，和 out 的借用冲突
        self.audit_windows(state);
        // 夜灯 gamma：只在色温变化时写一次 ioctl（`applied` 去重）
        if state.gamma_dirty {
            state.gamma_dirty = false;
            if let Some(gamma) = self.gamma.as_mut() {
                match gamma.apply(state.night_light) {
                    Ok(()) => {
                        tracing::debug!(temperature = state.night_light, "gamma LUT 已更新");
                        state.night_light_gamma = true;
                    }
                    Err(err) => {
                        // 写失败就退回叠加，别让用户以为夜灯坏了却什么都没变
                        tracing::warn!(%err, "写 gamma LUT 失败，退回叠加暖色");
                        self.gamma = None;
                        state.night_light_gamma = false;
                        state.mark_dirty();
                    }
                }
            }
        }

        // **动画必须每帧推进**。winit 后端在 Redraw 里调 `tick_animations`，
        // 而 DRM 这边以前漏了：于是打开动画永远不结束——窗口一直按"92% 缩放的
        // target"渲染，每帧都算"还在动"，`needs_redraw` 一直为真。
        // 表现就是"整屏每帧重绘 + 界面一直像在动画里"，鼠标一动更明显（lag）。
        // 动画推进每帧一次（不是每屏一次）；有动画就继续标脏。
        // 熄屏时不推进：否则动画会一直标脏，黑屏上还要每帧重绘。
        if !state.screen_off && state.tick_animations(std::time::Instant::now()) {
            state.mark_dirty();
        }

        // 快照：自己看帧，别让用户描述屏幕
        if let Some(path) = crate::backend::snapshot_path(self.frames_total) {
            match self.snapshot(state, &path) {
                Ok(()) => tracing::info!(path = %path.display(), "快照已保存"),
                Err(err) => tracing::warn!(%err, "快照失败"),
            }
        }
        // **一次只能有一个 in-flight flip**：上一次的 vblank 还没来就再提交，
        // KMS 会直接返回 EBUSY（实测日志里刷满 "Device or resource busy"，
        // 屏幕停在旧帧上——看起来就是"点了没反应、窗口不出现"）。

        // ---- 多输出：每块屏各自渲染、各自页翻转 ----
        //
        // 每块屏有自己的 gbm_surface / damage tracker / in-flight flip，互不影响。
        // 一块屏出错（例如拔线瞬间 CRTC 没了）不该拖死别的屏。
        for index in 0..self.outputs.len() {
            if let Err(err) = self.render_output(state, index) {
                tracing::warn!(index, %err, "渲染这块输出失败");
            }
        }

        // **渲染完必须 flush**。
        //
        // 这一帧里我们给客户端发了 `wl_buffer.release`（元素 drop 时）和
        // `wl_callback.done`（frame 回调）—— 它们只是排进 socket 缓冲区。
        // 以前只在"display fd 可读"的事件源里 flush，于是出现死锁：
        //   客户端等 buffer release → 我们等客户端发请求 → 谁都不动。
        // 表现就是**桌面冻在第一帧**（真机 4K 上稳定复现：commits/frames 都不再增长，
        // 而 GTK 自己认为 mapped=true、尺寸正常、主循环还在跑）。
        //
        // winit 后端一直是渲染后 flush 的，所以嵌套会话看不出这个问题。
        if let Err(err) = state.display_handle.flush_clients() {
            tracing::warn!(%err, "flush 客户端失败");
        }
        Ok(())
    }

    /// 渲染**一块**输出并翻上屏。
    fn render_output(&mut self, state: &mut crate::state::Mojia, index: usize) -> Result<(), String> {
        use smithay::{
            backend::{
                allocator::dmabuf::AsDmabuf,
                renderer::{element::AsRenderElements, Bind},
            },
            utils::{Physical, Rectangle, Scale, Size, Transform},
        };

        // 会话被挂起（VT 切走）时这块屏什么都不画
        if self
            .outputs
            .get(index)
            .map(|out| out.source.is_paused())
            .unwrap_or(true)
        {
            return Ok(());
        }
        let Some(out) = self.outputs.get_mut(index) else {
            return Ok(());
        };
        // 真 DPMS off 了就别画：CRTC 不接受提交，画了也是白耗 GPU。
        // 注意只判 `dpms_off`：嵌套后端 / DPMS 写失败时 `screen_off` 仍然要画一帧
        // 全黑（scene 已经空、清屏色是纯黑），否则屏幕会停在最后一帧。
        if out.dpms_off {
            return Ok(());
        }
        if out.pending_flip {
            return Ok(());
        }
        out.renders += 1;

        let output = out.output.clone();
        let output_geo = state
            .space
            .output_geometry(&output)
            .ok_or_else(|| "输出没有几何".to_string())?;
        let scale = Scale::from(1.0);
        let now = std::time::Instant::now();

        let cursor_pos = state
            .seat
            .get_pointer()
            .map(|pointer| pointer.current_location())
            .unwrap_or_default();
        let cursor_location = (cursor_pos.to_physical(scale)
            - state.pointer_element.hotspot().to_f64())
        .to_i32_round();

        // **必须先让 EGL context 指向我们这块 surface，再创建渲染元素**。
        //
        // 光标是 `MemoryRenderBuffer`：`render_elements()` 第一次调用时要把像素
        // **上传成纹理**，这需要 current context。以前这一步在
        // `make_current_with_surface()` 之前，纹理上传落空/失败，光标根本画不出来
        // —— 用户看到的就是"光标到处都是一团糟 / 有时有有时没有"，
        // 而日志里 `cursor_elements=1` 一切正常（元素在，只是没纹理）。
        // SAFETY: 主线程独占这个 context
        unsafe {
            self.renderer
                .egl_context()
                .make_current_with_surface(&out.source.egl_surface)
                .map_err(|err| format!("make_current 失败：{err}"))?;
        }

        let mut custom: Vec<crate::draws::CustomRenderElements<GlesRenderer>> = Vec::new();
        custom.extend(state.pointer_element.render_elements(
            &mut self.renderer,
            cursor_location,
            scale,
            1.0,
        ));
        self.last_cursor_elements = custom.len();

        let elements = crate::scene::scene_elements(
            &mut self.renderer,
            &output,
            output_geo,
            scale,
            state,
            |window| state.window_transform(window, now),
            custom,
        );

        // 记下"真的画出来了"的窗口（自检用：没出现的窗口要能报出来）。
        // 放在 `scene_elements` 之后、渲染之前：这里 `elements` 已经拿到了每个
        // 窗口的渲染结果，space 里的窗口就是"这一帧会画的东西"。
        {
            let mut unknown = 0usize;
            for window in state.space.elements() {
                // Shell 的面板/Dock 也在 space 里，但它们不是 wm 的"窗口"，
                // 不排除的话会天天报 "space 里有窗口在 wm 里找不到 id"
                if state.is_component(window) {
                    continue;
                }
                let size = window.geometry().size;
                if size.w <= 1 || size.h <= 1 {
                    continue;
                }
                match state.id_of(window) {
                    Some(id) => {
                        self.rendered_windows.insert(id);
                    }
                    None => unknown += 1,
                }
            }
            // 这个数字不为 0 就说明 `id_of` 在 space 的窗口上匹配失败
            // （自检会把明明已经画出来的窗口误报成"从未出现"）
            if unknown > 0 && out.renders.is_multiple_of(300) {
                tracing::warn!(unknown, "space 里有窗口在 wm 里找不到 id");
            }
        }

        // damage 跟踪的 `age` = "这块 buffer 上一次被写是几帧前"：
        // 0 表示内容未知（整屏重画），N 表示可以复用 N 帧前的内容。
        //
        // 以前这里是"猜"：写死 2（假设双缓冲）结果在 NVIDIA 上出现光标拖影
        // （它分配了不止 2 块 buffer），于是又退回 0 = 每帧整屏重绘。
        // 现在直接问 EGL：`eglQuerySurface(EGL_BUFFER_AGE_EXT)` 给出的就是真实
        // 年龄；拿不到（驱动不支持）或要求强制全画时才用 0（保守但正确）。
        // 注意：**必须在 bind 之前问**（bind 会拿走 egl_surface 的可变借用）。
        let mut age = match out.source.egl_surface.buffer_age() {
            Some(age) if age > 0 => age as usize,
            _ => 0,
        };
        if self.damage_age > 0 && !out.renders.is_multiple_of(60) {
            // 调试用：`MOJIA_DAMAGE_AGE=N` 强制指定年龄（排查伤害问题时用）
            age = self.damage_age;
        }

        let t_render = std::time::Instant::now();
        // context 已经在上面切好了（元素创建之前），这里直接绑定
        {
            let mut target = self
                .renderer
                .bind(&mut out.source.egl_surface)
                .map_err(|err| format!("绑定 EGL 表面失败：{err}"))?;
            // 熄屏时清屏色用纯黑（场景本身已经不画东西了）
            let clear = if state.screen_off { [0.0, 0.0, 0.0, 1.0] } else { CLEAR_COLOR };
            let result = out
                .damage
                .render_output(&mut self.renderer, &mut target, age, &elements, clear)
                .map_err(|err| format!("渲染失败：{err}"))?;
            if let Some(damage) = result.damage {
                for rect in damage {
                    out.stats.damage_area +=
                        i64::from(rect.size.w.max(0)) * i64::from(rect.size.h.max(0));
                }
            }
            result.sync.wait().map_err(|err| format!("等待渲染完成失败：{err}"))?;
        }

        let render_us = t_render.elapsed().as_micros();
        let t_swap = std::time::Instant::now();

        // swap 之前再确认一次 current（finish 里的 cleanup 可能切走，§42/§43）
        // SAFETY: 同上
        unsafe {
            self.renderer
                .egl_context()
                .make_current_with_surface(&out.source.egl_surface)
                .map_err(|err| format!("swap 前 make_current 失败：{err}"))?;
        }
        out.source
            .egl_surface
            .swap_buffers(None)
            .map_err(|err| format!("swap_buffers 失败：{err}"))?;

        // SAFETY: 刚 swap 过，同一时刻只有一块前缓冲被 lock
        let bo = unsafe { out.source.surface.lock_front_buffer() }
            .map_err(|err| format!("lock_front_buffer 失败：{err}"))?;
        let buffer = GbmBuffer::from_bo(bo, true);
        let dmabuf = buffer.export().map_err(|err| format!("导出 dmabuf 失败：{err}"))?;
        let framebuffer = smithay::backend::drm::gbm::framebuffer_from_dmabuf(
            self.drm.device_fd(),
            &self.gbm,
            &dmabuf,
            true,
            true,
        )
        .map_err(|err| format!("framebuffer_from_dmabuf 失败：{err}"))?;

        let swap_us = t_swap.elapsed().as_micros();
        let t_flip = std::time::Instant::now();

        let (width, height) = out.size;
        let plane = smithay::backend::drm::PlaneState {
            handle: out.surface.plane(),
            config: Some(smithay::backend::drm::PlaneConfig {
                src: Rectangle::from_size(Size::<f64, smithay::utils::Buffer>::from((
                    f64::from(width),
                    f64::from(height),
                ))),
                dst: Rectangle::from_size(
                    Size::<i32, Physical>::from((i32::from(width), i32::from(height))),
                ),
                transform: Transform::Normal,
                alpha: 1.0,
                damage_clips: None,
                fb: *framebuffer.as_ref(),
                fence: None,
            }),
        };

        let result = if out.flipped {
            out.surface.page_flip([plane], true)
        } else {
            out.surface.commit([plane], true)
        };
        result.map_err(|err| format!("提交帧失败：{err}"))?;

        // 新的一帧已经提交，这时才能安全释放上一帧的资源（见 `held` 的注释）
        let previous = out.held.replace((framebuffer, buffer, dmabuf));
        drop(previous);
        // 给客户端发 frame callback：**不发给客户端，它们就只在首次映射时画一帧**。
        // 少了这一步的表现是：Dock/面板内容不更新、新窗口（gtk4-demo）永远不显示。
        // winit 后端一直有这段（见 backend/winit.rs 的 send_frame），DRM 之前漏了。
        let elapsed = state.start_time.elapsed();
        if let Some(output) = state.space.outputs().next().cloned() {
            state.space.elements().for_each(|window| {
                window.send_frame(&output, elapsed, Some(std::time::Duration::ZERO), |_, _| {
                    Some(output.clone())
                })
            });
            let layers: Vec<_> = {
                let map = smithay::desktop::layer_map_for_output(&output);
                map.layers().cloned().collect()
            };
            for layer in layers {
                layer.send_frame(&output, elapsed, Some(std::time::Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
            }
        }
        state.space.refresh();
        state.popups.cleanup();

        let flip_us = t_flip.elapsed().as_micros();
        let render_ms = render_us / 1000;
        let swap_ms = swap_us / 1000;
        let flip_ms = flip_us / 1000;
        // 一帧超过 100ms 就报：DRM 上"卡好几秒"必须先知道卡在哪一段
        // （渲染 / swap / 提交页翻转）。正常应该只有几毫秒。
        if render_ms + swap_ms + flip_ms > 100 {
            tracing::warn!(render_ms, swap_ms, flip_ms, "这一帧很慢");
        }

        // 性能累计（每 60 帧输出一次平均值）
        {
            let now = std::time::Instant::now();
            if let Some(last) = out.stats.last_commit {
                out.stats.interval_ms += now.duration_since(last).as_millis();
            }
            out.stats.last_commit = Some(now);
            out.stats.age_total += age as u128;
            out.stats.render_us += render_us;
            out.stats.swap_us += swap_us;
            out.stats.flip_us += flip_us;
            out.stats.frames += 1;
            if out.stats.frames >= 60 {
                let n = out.stats.frames as u128;
                let total_px = i64::from(width) * i64::from(height) * out.stats.frames as i64;
                tracing::info!(
                    interval_ms = out.stats.interval_ms / n,
                    render_us = out.stats.render_us / n,
                    swap_us = out.stats.swap_us / n,
                    flip_us = out.stats.flip_us / n,
                    damage_percent =
                        (out.stats.damage_area as f64 / total_px as f64 * 100.0).round(),
                    age_avg = out.stats.age_total / n,
                    vblank_ms = out.stats.vblank_ms.checked_div(out.stats.vblanks as u128).unwrap_or(0),
                    vblanks = out.stats.vblanks,
                    "帧耗时（60 帧平均）"
                );
                out.stats = FrameStats {
                    last_commit: out.stats.last_commit,
                    ..FrameStats::default()
                };
            }
        }

        // **发 frame callbacks**（以前从来没发过，见 scene::send_frame_callbacks 的注释）
        crate::scene::send_frame_callbacks(state, &out.output, now);

        out.pending_flip = true;
        out.frames += 1;
        state.frames_committed += 1;
        if out.flipped {
            // 每 60 帧打一条**或者每 5 秒至少一条**。
            //
            // 为什么不能只看 60 帧：空闲设计是"没有脏区就不画"，桌面静下来之后
            // 只有面板时钟一秒一帧 —— 25 秒的会话根本到不了第 60 帧，日志里
            // 就一条"帧循环"都看不到（启动自检因此误报 FAIL）。
            let report_due = out
                .last_report
                .map(|last| now.duration_since(last).as_secs() >= 5)
                .unwrap_or(true);
            if out.frames.is_multiple_of(60) || report_due {
                out.last_report = Some(now);
                let pointer = state
                    .seat
                    .get_pointer()
                    .map(|pointer| pointer.current_location())
                    .unwrap_or_default();
                tracing::info!(
                    frames = out.frames,
                    renders = out.renders,
                    width,
                    height,
                    cursor_elements = self.last_cursor_elements,
                    pointer = ?(pointer.x, pointer.y),
                    "帧循环在跑"
                );
            }
        } else {
            tracing::info!(width, height, "第一帧已上屏（modeset）");
        }
        out.flipped = true;
        state.needs_redraw = false;
        Ok(())
    }
}

/// 给 `state.backend` 用的句柄。
struct DrmHandle {
    runtime: std::rc::Rc<std::cell::RefCell<DrmRuntime>>,
}

impl crate::backend::BackendHandle for DrmHandle {
    fn request_repaint(&self) {
        // 帧由 vblank 驱动：这里不需要做事（`mark_dirty` 已经置了 needs_redraw）
    }

    fn import_dmabuf(
        &self,
        dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: smithay::wayland::dmabuf::ImportNotifier,
    ) {
        use smithay::backend::renderer::ImportDma;
        let Ok(mut runtime) = self.runtime.try_borrow_mut() else {
            notifier.failed();
            return;
        };
        match runtime.renderer.import_dmabuf(dmabuf, None) {
            Ok(_) => {
                let _ = notifier.successful::<crate::state::Mojia>();
            }
            Err(err) => {
                tracing::warn!(%err, "导入客户端 dmabuf 失败");
                notifier.failed();
            }
        }
    }

    fn capture_window_to_dmabuf(
        &self,
        state: &mut crate::state::Mojia,
        window: &smithay::desktop::Window,
        dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
    ) -> Result<(), String> {
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        runtime.prepare_capture_context()?;
        let renderer = &mut runtime.renderer;
        crate::backend::capture_window_into_dmabuf(renderer, state, window, dmabuf)
    }

    fn capture_cursor(
        &self,
        state: &mut crate::state::Mojia,
        size: (i32, i32),
    ) -> Result<crate::backend::CaptureFrame, String> {
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        runtime.prepare_capture_context()?;
        let renderer = &mut runtime.renderer;
        crate::backend::capture_cursor_frame(renderer, state, size)
    }

    fn capture_window(
        &self,
        state: &mut crate::state::Mojia,
        window: &smithay::desktop::Window,
        target: (i32, i32),
    ) -> Result<crate::backend::CaptureFrame, String> {
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        runtime.prepare_capture_context()?;
        let renderer = &mut runtime.renderer;
        crate::backend::capture_window_frame(renderer, state, window, target)
    }

    fn capture_region(
        &self,
        state: &mut crate::state::Mojia,
        output: &smithay::output::Output,
        region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        include_cursor: bool,
    ) -> Result<crate::backend::CaptureFrame, String> {
        // 渲染器在 RefCell 里：渲染进行中拿不到，这时只能回 failed 让客户端重试
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        // 多输出：**按名字**挑屏（区域坐标是这块屏内部的，不能拿全局坐标去猜）
        let index = runtime
            .outputs
            .iter()
            .position(|item| &item.output == output)
            .ok_or_else(|| format!("没有这块输出：{}", output.name()))?;
        runtime.prepare_capture_context_for(index)?;
        let Some(item) = runtime.outputs.get(index) else {
            return Err("没有输出（显示器拔了？）".into());
        };
        let size = item.size_i32();
        let renderer = &mut runtime.renderer;
        crate::backend::capture_region_frame(renderer, state, output, size, region, include_cursor)
    }

    fn capture_region_to_dmabuf(
        &self,
        state: &mut crate::state::Mojia,
        output: &smithay::output::Output,
        _region: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        dmabuf: &smithay::backend::allocator::dmabuf::Dmabuf,
    ) -> Result<(), String> {
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        let index = runtime
            .outputs
            .iter()
            .position(|item| &item.output == output)
            .ok_or_else(|| format!("没有这块输出：{}", output.name()))?;
        runtime.prepare_capture_context_for(index)?;
        let Some(item) = runtime.outputs.get(index) else {
            return Err("没有输出（显示器拔了？）".into());
        };
        let size = item.size_i32();
        let renderer = &mut runtime.renderer;
        crate::backend::capture_into_dmabuf(renderer, state, output, size, dmabuf)
    }

    fn pending_flip(&self) -> bool {
        match self.runtime.try_borrow() {
            Ok(runtime) => runtime.outputs.iter().any(|out| out.pending_flip),
            // 渲染正忙 = 大概率有一次翻转在飞
            Err(_) => true,
        }
    }

    fn set_dpms(&self, _state: &mut crate::state::Mojia, on: bool) {
        let Ok(mut runtime) = self.runtime.try_borrow_mut() else {
            tracing::warn!("熄屏时渲染器正忙，忽略这一次切换");
            return;
        };
        runtime.set_dpms(on);
    }

    fn compensate_transform(&self, transform: smithay::utils::Transform) -> smithay::utils::Transform {
        // DRM 必须带一层翻转（§56），用户方向 = 内部方向复合一次翻转
        crate::backend::flip_compose(transform)
    }

    fn apply_output_changes(
        &self,
        state: &mut crate::state::Mojia,
        changes: &[crate::backend::OutputChange],
    ) -> Result<(), String> {
        // 配置来自 wayland 请求（不在渲染中间），借用基本一定成功；
        // 万一正在渲染就明确回报"稍后重试"，而不是悄悄不生效。
        let mut runtime = self
            .runtime
            .try_borrow_mut()
            .map_err(|_| "渲染器正忙（稍后重试）".to_string())?;
        runtime.apply_output_changes(state, changes)?;
        // 热插拔/改分辨率之后，绑定着 wlr-output-management 的客户端要看到新状态
        crate::handlers::output_management::sync_managers(state);
        Ok(())
    }
}

/// `mojia-comp --drm`：用 DRM/KMS 起一个真正的会话。
///
/// 必须在自己的 VT 上跑（`Ctrl+Alt+F3` 登录后执行）。**没有输入支持**（libinput 还没接），
/// 所以这一版的用法是 `--shell --command <程序>`：能看见桌面，但暂时没法用鼠标键盘操作。
pub fn init(
    event_loop: &mut smithay::reexports::calloop::EventLoop<'static, crate::state::Mojia>,
    state: &mut crate::state::Mojia,
) -> Result<(), Box<dyn std::error::Error>> {
    use smithay::{
        backend::session::{Event as SessionEvent, Session},
        output::{Mode as OutputMode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    };

    let seat = std::env::var("MOJIA_SEAT").unwrap_or_else(|_| "seat0".into());

    // ---- 0) 看门狗：这一版还在 bring-up，必须有"自己退出"的保险 ----
    //
    // 为什么必须有：我们通过 libseat TakeControl 之后，VT 切换要**由我们 ack**
    // （VT_PROCESS 模式）。如果事件循环卡住不 ack，用户按 Ctrl+Alt+F2 是没反应的
    // （踩过：整块屏幕黑着、切不回来）。看门狗到点直接退出进程，
    // 进程一死 logind 就收回设备、控制台恢复。
    let watchdog_secs: u64 = std::env::var("MOJIA_DRM_WATCHDOG")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(90);
    if watchdog_secs > 0 {
        std::thread::Builder::new()
            .name("mojia-drm-watchdog".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(watchdog_secs));
                eprintln!(
                    "mojia-comp: DRM 看门狗触发（{watchdog_secs}s），退出以便恢复控制台。\
                     可用 MOJIA_DRM_WATCHDOG=0 关掉。"
                );
                std::process::exit(0);
            })
            .ok();
        info!(watchdog_secs, "DRM 看门狗已就绪（到点自动退出）");
    }

    // ---- 1) 会话：notifier 直接插进合成器的事件循环（pause/resume 也在这里）----
    let (mut session, notifier) =
        LibSeatSession::new().map_err(|err| format!("libseat 会话创建失败：{err}"))?;
    let paused = std::rc::Rc::new(std::cell::Cell::new(false));
    let paused_for_page_flip = paused.clone();
    let paused_for_events = paused.clone();
    // 热插拔也要能读这个标志（新建的输出要跟着会话的暂停状态走）
    let paused_for_hotplug_cell = paused.clone();
    // runtime 在设备打开之后才建好；会话事件里通过这个槽位触发一次重绘
    let runtime_slot: std::rc::Rc<
        std::cell::RefCell<Option<std::rc::Rc<std::cell::RefCell<DrmRuntime>>>>,
    > = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot_for_events = runtime_slot.clone();
    event_loop
        .handle()
        .insert_source(notifier, move |event, _, state| match event {
            SessionEvent::ActivateSession => {
                info!("会话激活（resume）");
                paused_for_events.set(false);
                // VT 切回来时内核可能已经复位了 CRTC 状态（gamma 表也在其中），
                // 所以重新写一次夜灯 LUT
                state.gamma_dirty = true;
                state.mark_dirty();
                // VT 切回来之后必须立刻重画一帧（暂停期间没有页翻转，也就没有 vblank）
                let runtime = slot_for_events.borrow().clone();
                if let Some(runtime) = runtime {
                    if let Ok(mut runtime) = runtime.try_borrow_mut() {
                        if let Err(err) = runtime.render(state) {
                            tracing::warn!(%err, "resume 后重绘失败");
                        }
                    }
                }
            }
            SessionEvent::PauseSession => {
                info!("会话被挂起（VT 切走）");
                paused_for_events.set(true);
            }
        })
        .map_err(|err| format!("插入会话事件源失败：{err}"))?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
    while !session.is_active() && std::time::Instant::now() < deadline {
        event_loop.dispatch(Some(std::time::Duration::from_millis(50)), state)?;
    }
    if !session.is_active() {
        return Err("会话没有激活：请在自己的 VT（Ctrl+Alt+F3 登录）上以普通用户运行".into());
    }
    info!("libseat 会话就绪");

    // ---- 2) 打开 GPU 与输出 ----
    let udev = UdevBackend::new(&seat).map_err(|err| format!("udev 后端创建失败：{err}"))?;
    let path = udev
        .device_list()
        .map(|(_, path)| path.to_path_buf())
        .next()
        .ok_or("udev 里没有 GPU")?;

    let fd = session
        .open(&path, OFlags::RDWR | OFlags::CLOEXEC)
        .map_err(|err| format!("会话打不开 {}：{err}", path.display()))?;
    let master = acquire_master(&fd).is_ok() || is_master(&fd);
    if !master {
        return Err("拿不到 DRM master（VT 状态不对？Ctrl+Alt+F2 再切回来重试）".into());
    }
    let outputs = fd.try_clone().map(|clone| read_outputs(&Card(clone))).unwrap_or_default();
    let target = outputs
        .iter()
        .find(|output| output.connected && output.crtc_handle.is_some() && output.mode.is_some())
        .cloned()
        .ok_or("没有已连接的输出")?;
    let crtc = target.crtc_handle.ok_or("没有 CRTC")?;
    let mode = target.mode.ok_or("没有模式")?;
    let (width, height) = mode.size();
    info!(
        connector = %target.connector,
        width,
        height,
        refresh = mode.vrefresh(),
        "接管输出"
    );

    // ---- 3) DRM 设备 / GBM / 渲染器 ----
    let drm_fd = DrmDeviceFd::new(DeviceFd::from(
        fd.try_clone().map_err(|err| format!("dup fd 失败：{err}"))?,
    ));
    let (mut drm_device, drm_notifier) =
        DrmDevice::new(drm_fd, false).map_err(|err| format!("DrmDevice 失败：{err}"))?;

    let fd_for_control = Arc::new(
        fd.try_clone()
            .map_err(|err| format!("dup fd 失败（热插拔对账要用）：{err}"))?,
    );
    let fd = Arc::new(fd);
    let gbm = GbmDevice::new(fd.clone()).map_err(|err| format!("GbmDevice 失败：{err}"))?;
    // SAFETY: 主线程独占；gbm 活得比 display 久
    let display = unsafe { EGLDisplay::new(gbm.clone()) }
        .map_err(|err| format!("EGLDisplay(GBM) 失败：{err}"))?;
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
    let mut renderer =
        unsafe { GlesRenderer::new(context) }.map_err(|err| {
            explain_egl_failure();
            format!("GlesRenderer 失败：{err}")
        })?;

    // ---- 4) 输出（Wayland 客户端看到的那一个）----
    let output_mode = OutputMode {
        size: smithay::utils::Size::from((i32::from(width), i32::from(height))),
        refresh: i32::try_from(mode.vrefresh() * 1000).unwrap_or(60_000),
    };
    let output = Output::new(
        format!("mojia-drm-{}", target.connector),
        PhysicalProperties {
            // 物理尺寸（毫米）暂时留 0：EDID 里的厘米值不太可信，比例缩放用不到
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Mojia".into(),
            model: target.connector.clone(),
        },
    );
    let _global = output.create_global::<crate::state::Mojia>(&state.display_handle);
    // 输出变换：用 `MOJIA_DRM_TRANSFORM=flipped|normal` 切换，默认 normal。
    //
    // 这两者的差别只有一处：`OutputDamageTracker` 会不会把场景上下翻过来画。
    // 之前一轮改成 Flipped180，用户仍反馈"点 Dock 没反应、鼠标在别的层"，
    // 而日志显示点击的**逻辑坐标**正好落在 Dock 矩形上（y≈2105）——
    // 说明坐标是对的、画出来的东西可能是翻的。改成可切换，用一次运行定死。
    // **实测结论**：DRM 后端必须 `Flipped180`。
    //   - Normal：整幅画面上下颠倒（面板跑到下面、Dock 跑到上面），但指针坐标是对的
    //     ——于是"看到的位置"和"点的位置"对不上；
    //   - Flipped180：`OutputDamageTracker` 把场景翻过来画，正好抵消 GL 帧缓冲
    //     "原点在左下"这件事，画面与指针就一致了。
    // 想复现那个颠倒的画面：`MOJIA_DRM_TRANSFORM=normal`。
    let user_transform = user_transform_from_env();
    let transform = crate::backend::flip_compose(user_transform);
    info!(?user_transform, ?transform, "输出变换（用户方向 → 内部方向）");
    output.change_current_state(
        Some(output_mode),
        Some(transform),
        Some(OutputScale::Fractional(1.0)),
        Some((0, 0).into()),
    );
    // 所有模式都挂上（和 `attach_output` 里那段一致：`wlr-randr` 打的就是这张表）
    for kms in &target.all_modes {
        let (mode_w, mode_h) = kms.size();
        output.add_mode(OutputMode {
            size: (i32::from(mode_w), i32::from(mode_h)).into(),
            refresh: i32::try_from(kms.vrefresh() * 1000).unwrap_or(60_000),
        });
    }
    output.set_preferred(output_mode);
    state.space.map_output(&output, (0, 0));

    info!(connector = %target.connector, width, height, "输出已映射到 space");

    // ---- 5) dmabuf 全局（客户端要零拷贝）----
    {
        let (dmabuf_state, dmabuf_global, dmabuf_feedback, capture_targets) =
            crate::backend::init_dmabuf(&mut renderer, &state.display_handle);
        state.dmabuf_state = dmabuf_state;
        state.dmabuf_global = Some(dmabuf_global);
        state.dmabuf_feedback = dmabuf_feedback;
        if let Some((device, formats)) = capture_targets {
            state.capture_dmabuf_device = Some(device);
            state.capture_dmabuf_formats = formats;
        }
    }

    // ---- 6) 光标（还没有输入，先有个箭头）----
    let cursor = crate::cursor::load_cursor(1);
    state.pointer_element.set_buffer(cursor.buffer, cursor.hotspot, cursor.size);

    // ---- 7) DRM surface + 一块复用的 gbm_surface ----
    let surface = drm_device
        .create_surface(crtc, mode, &[target.connector_handle])
        .map_err(|err| format!("create_surface 失败：{err}"))?;
    let mut gpu_shim = Gpu {
        node: DrmNode::from_path(&path).map_err(|err| format!("不是 DRM 节点：{err}"))?,
        path: Some(path.clone()),
        gbm: gbm.clone(),
        renderer,
        drm: None,
        drm_notifier: None,
        outputs,
        via_session: true,
        master,
        notes: Vec::new(),
    };
    let mut source = FrameSource::new(&mut gpu_shim.renderer, &gpu_shim.gbm, (width, height))?;
    source.set_paused(paused_for_page_flip.clone());
    let damage = smithay::backend::renderer::damage::OutputDamageTracker::from_output(&output);
    crate::backend::log_snapshot_config();

    // 夜灯：能拿到 CRTC 就直接写 gamma 表（正解），拿不到就退回叠加暖色
    let gamma = match GammaController::new(drm_device.device_fd().clone(), surface.crtc()) {
        Ok(controller) => {
            info!("夜灯：gamma LUT 可用（CRTC 支持 gamma 通道）");
            Some(controller)
        }
        Err(err) => {
            warn!(%err, "夜灯：拿不到 gamma 通道，退回叠加暖色");
            None
        }
    };
    state.night_light_gamma = gamma.is_some();
    state.gamma_dirty = true;

    let runtime = std::rc::Rc::new(std::cell::RefCell::new(DrmRuntime {
        renderer: gpu_shim.renderer,
        gbm,
        drm: drm_device,
        control_fd: fd_for_control,
        // 首次接管：直接装好（热插拔走 `attach_output`，两条路共用同一段代码）
        outputs: vec![DrmOutput {
            surface,
            source,
            output: output.clone(),
            connector: target.connector.clone(),
            connector_handle: target.connector_handle,
            dpms_off: false,
            size: (width, height),
            damage,
            flipped: false,
            frames: 0,
            renders: 0,
            stats: FrameStats::default(),
            pending_flip: false,
            last_vblank: None,
            last_report: None,
            held: None,
        }],
        // 默认 **0**（每帧整屏重画）。`age=N` 的语义是"这块 buffer 上一次被写是
        // N 帧前"，而我们用的是 gbm_surface 自己的 buffer 池，NVIDIA 的 EGL 会
        // 分配不止 2 块——写死 2 会漏画，屏幕上就是**光标拖影**（实测过）。
        // 想实验就 `MOJIA_DAMAGE_AGE=3`，看到拖影就说明猜小了。
        damage_age: std::env::var("MOJIA_DAMAGE_AGE")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0),
        last_error_at: std::time::Instant::now(),
        gamma,
        last_cursor_elements: 0,
        rendered_windows: std::collections::HashSet::new(),
        last_window_audit: 0,
        frames_total: 0,
        paused: Some(paused_for_page_flip.clone()),
    }));

    info!("DrmHandle 已挂到 state.backend");
    state.backend = Some(std::rc::Rc::new(DrmHandle { runtime: runtime.clone() }));

    // ---- 8) 让子进程默认连到我们 ----
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    // ---- 9) 帧循环 ----
    //
    // 为什么不用 vblank 驱动：vblank 事件来自**页翻转**，如果某一帧没有脏区我们就
    // 不翻转，于是再也收不到事件 —— 循环就此断掉（第一版黑屏就是这么来的）。
    // 这里改成 8ms 的定时器：脏了就渲染，不脏就什么都不做。
    let for_frames_timer = runtime.clone();
    let for_vblank = runtime.clone();
    use smithay::reexports::calloop::{
        timer::{TimeoutAction, Timer},
        EventLoop,
    };
    let timer = Timer::from_duration(std::time::Duration::from_millis(4));
    let _: Option<&EventLoop<'static, crate::state::Mojia>> = None;
    event_loop
        .handle()
        .insert_source(timer, move |_, _, state| {
            // 4ms 后再来一次（脏了才画，空闲时只是空转一次回调）
            let again = TimeoutAction::ToDuration(std::time::Duration::from_millis(4));
            if !state.needs_redraw {
                // **有人等 frame callback 就得再出一帧**。
                //
                // 客户端（GTK）改了界面之后会调 `wl_surface.frame()` 要回调，
                // 但**不会**提交 buffer —— 所以合成器这边看起来"没有脏区"。
                // 不去主动看一眼的话：客户端永远等不到回调 → 再也不重绘 →
                // 桌面冻在第一帧（真机 4K 上表现为 `frames` 不增长）。
                if crate::scene::has_pending_frames(state) {
                    state.wake_count += 1;
                    tracing::debug!("有客户端在等 frame callback，主动出一帧");
                    state.needs_redraw = true;
                } else {
                    return again;
                }
            }
            if let Ok(mut runtime) = for_frames_timer.try_borrow_mut() {
                // **上一次页翻转还没回来就别抢着画**：这时不消费脏标记，
                // 等 vblank 到了下一 tick 再画。
                if runtime.outputs.iter().any(|out| out.pending_flip) {
                    return again;
                }
                // **必须消费掉脏标记**。以前漏了这一行，`needs_redraw` 永远是 true
                // —— 于是每 8ms 都全屏重绘一帧（4K 单帧 ~30ms），空闲时 CPU/GPU
                // 也一直满载，鼠标一动就掉帧（用户看到的"lag 严重"）。
                state.needs_redraw = false;
                if let Err(err) = runtime.render(state) {
                    // 同一条错误不要每 8ms 刷一次（之前 EBUSY 把日志刷了 5000 行）
                    let now = std::time::Instant::now();
                    if now.duration_since(runtime.last_error_at) > std::time::Duration::from_secs(2)
                    {
                        runtime.last_error_at = now;
                        tracing::warn!(%err, "渲染帧失败");
                    }
                }
            }
            again
        })
        .map_err(|err| format!("插入帧定时器失败：{err}"))?;

    // vblank：清掉 in-flight 标记，并**立刻**渲染下一帧。
    //
    // 为什么不能只等 8ms 定时器：vblank 到来 → 定时器最多 8ms 后才开始渲染
    // （渲染本身 ~10ms）→ swap + 提交 flip 时已经过了下一个 vblank，白等一整个
    // 刷新周期。4K 上实测就是 **30fps**（每个刷新周期只出一帧，33ms/帧）。
    // 在 vblank 回调里马上开工，才能把 flip 提交赶在下一个 vblank 之前。
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, state| {
            use smithay::backend::drm::DrmEvent;
            match event {
                DrmEvent::VBlank(crtc) => {
                    // 上一帧真的上屏了：允许下一帧提交（按 crtc 找到对应输出）
                    let Ok(mut runtime) = for_vblank.try_borrow_mut() else {
                        return;
                    };
                    {
                        let now = std::time::Instant::now();
                        // 多输出：vblank 是按 CRTC 来的，找到对应那块屏清标记
                        let Some(out) =
                            runtime.outputs.iter_mut().find(|out| out.surface.crtc() == crtc)
                        else {
                            // 刚拔掉的输出（或者不是我们用的 CRTC）：忽略，
                            // 别去清别人的 in-flight 标记
                            return;
                        };
                        out.pending_flip = false;
                        if let Some(last) = out.last_vblank {
                            out.stats.vblank_ms += now.duration_since(last).as_millis();
                            out.stats.vblanks += 1;
                        }
                        out.last_vblank = Some(now);
                    }
                    if !state.needs_redraw {
                        return;
                    }
                    state.needs_redraw = false;
                    if let Err(err) = runtime.render(state) {
                        let now = std::time::Instant::now();
                        if now.duration_since(runtime.last_error_at)
                            > std::time::Duration::from_secs(2)
                        {
                            runtime.last_error_at = now;
                            tracing::warn!(%err, "vblank 后渲染失败");
                        }
                    }
                }
                DrmEvent::Error(err) => tracing::warn!(%err, "DRM 事件错误"),
            }
        })
        .map_err(|err| format!("插入 DRM 事件源失败：{err}"))?;

    // ---- 9.5) 热插拔：udev 的 connector 变化 ----
    //
    // 以前 `UdevBackend` 只在启动时用来找 GPU 路径，插拔显示器**完全没人管**：
    // 拔掉线 → 屏幕停在最后一帧，合成器继续往一个不存在的 CRTC 提交（EBUSY 刷屏）；
    // 插回来 → 也不会重新 modeset。现在把 udev 当事件源接进来：任何变化都去
    // 和 sysfs 对一遍账（`refresh_outputs`），该摘的摘、该接的接。
    {
        let for_hotplug = runtime.clone();
        let paused_for_hotplug = paused_for_hotplug_cell.clone();
        let udev = UdevBackend::new(&seat).map_err(|err| format!("udev 后端创建失败：{err}"))?;
        event_loop
            .handle()
            .insert_source(udev, move |event, _, state: &mut crate::state::Mojia| {
                use smithay::backend::udev::UdevEvent;
                let interesting = matches!(
                    event,
                    UdevEvent::Changed { .. } | UdevEvent::Added { .. } | UdevEvent::Removed { .. }
                );
                if !interesting {
                    return;
                }
                tracing::debug!(?event, "udev: DRM 设备变化，开始对账");
                if let Ok(mut runtime) = for_hotplug.try_borrow_mut() {
                    runtime.refresh_outputs(state, paused_for_hotplug.clone());
                }
            })
            .map_err(|err| format!("插入 udev 事件源失败：{err}"))?;
    }

    // ---- 7.5) 多输出：把**其余**已连接的显示器也接上 ----
    //
    // 上面的 bootstrap 只接管了"找到的第一块"（历史原因：那时只支持单输出）。
    // 别的连接器以前靠 udev 的 Changed 事件才被接上 —— 开机就在的屏要等下一次
    // 插拔才出现，等于"插了两块屏，开机只有一块亮"。
    {
        let mut guard = runtime.borrow_mut();
        guard.refresh_outputs(state, paused_for_page_flip.clone());
        let count = guard.outputs.len();
        if count > 1 {
            info!(outputs = count, "多输出：启动时接管了全部显示器");
        }
    }

    // 填槽位（resume 时要用）
    *runtime_slot.borrow_mut() = Some(runtime.clone());

    // 第一帧必须主动提交：vblank 事件来源于页翻转，不先翻一次就永远等不到事件
    state.mark_dirty();
    {
        let mut runtime = runtime.borrow_mut();
        if let Err(err) = runtime.render(state) {
            tracing::error!(%err, "第一帧渲染失败");
            return Err(format!("第一帧渲染失败：{err}").into());
        }
    }

    // ---- 10) 输入：libinput（设备通过会话的 open/close 拿到）----
    {
        use smithay::{
            backend::libinput::{LibinputInputBackend, LibinputSessionInterface},
            reexports::input::Libinput,
        };
        let mut context = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
        // 这个 API 的 Err 是 `()`（libinput 的 udev_assign_seat 只返回 -1）
        context.udev_assign_seat(&seat).map_err(|()| "libinput 分配 seat 失败".to_string())?;

        // **先把"已经在座上的设备"枚举出来**，别指望 `DeviceAdded` 事件。
        //
        // 踩过：真机上跑起来日志里只有 `指针设置下发完成 devices=0` ——
        // 也就是说鼠标速度/自然滚动这些设置**一个设备都没应用**。原因是
        // `udev_assign_seat` 之后的初始设备事件要等事件源第一次 dispatch 才出来，
        // 而 Shell 可能在那之前就把设置发过来了；更糟的是某些版本/时序下这批
        // 初始 DeviceAdded 事件根本不会以我们期望的顺序出现。
        // 这里自己 dispatch 一次、把 Device 事件吃掉：确定性地拿到设备列表。
        let mut enumerated = 0usize;
        if let Err(err) = context.dispatch() {
            warn!(%err, "libinput 初始 dispatch 失败");
        }
        loop {
            let mut events = Vec::new();
            for event in context.by_ref() {
                events.push(event);
            }
            if events.is_empty() {
                break;
            }
            for event in events {
                if let smithay::reexports::input::Event::Device(
                    smithay::reexports::input::event::DeviceEvent::Added(event),
                ) = event
                {
                    use smithay::reexports::input::event::EventTrait as _;
                    state.note_input_device(event.device());
                    enumerated += 1;
                }
            }
        }
        info!(devices = enumerated, "libinput 初始设备枚举");
        event_loop
            .handle()
            .insert_source(
                LibinputInputBackend::new(context),
                |event, _, state: &mut crate::state::Mojia| {
                    // 设备登记必须在这里做：只有具体后端拿得到 `libinput::Device`
                    // （泛型的 `I::Device` 没有 Clone，列不出来也就没法重新配置）
                    if let smithay::backend::input::InputEvent::DeviceAdded { device } = &event {
                        state.note_input_device(device.clone());
                    }
                    state.process_input_event(event);
                },
            )
            .map_err(|err| format!("插入 libinput 事件源失败：{err}"))?;
        info!("libinput 已接入（键盘/指针/滚轮）");
    }

    info!("DRM 后端就绪");
    Ok(())
}
