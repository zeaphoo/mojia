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
        drm::DrmNode,
        egl::{EGLContext, EGLDisplay},
        renderer::{gles::GlesRenderer, ImportDma},
        session::{libseat::LibSeatSession, Session},
        udev::UdevBackend,
    },
    reexports::{
        drm::control::{
            connector::State as ConnectorState,
            Device as ControlDevice,
        },
        drm::Device as DrmDeviceTrait,
        rustix::fs::OFlags,
    },
};

/// 一颗已经打开的 GPU。
pub struct Gpu {
    /// DRM 设备的身份（第二阶段建 Output 要用）
    #[allow(dead_code)]
    pub node: DrmNode,
    pub path: Option<std::path::PathBuf>,
    #[allow(dead_code)]
    pub gbm: GbmDevice<Arc<OwnedFd>>,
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
    pub connector: String,
    pub connected: bool,
    /// 只有 DRM master 才看得到（非 master 时恒为 None）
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
        Ok(Gpu { node, path: Some(path.to_path_buf()), gbm, renderer, outputs, via_session })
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

fn current_crtc(
    card: &Card,
    encoder: Option<smithay::reexports::drm::control::encoder::Handle>,
) -> Option<String> {
    let encoder = encoder?;
    let info = card.get_encoder(encoder).ok()?;
    // 非 master 时这里恒为 None（内核只对 master 报告），所以 `-` 是正常结果
    info.crtc().map(|crtc| format!("{crtc:?}"))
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
