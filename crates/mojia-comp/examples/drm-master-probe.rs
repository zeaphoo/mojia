//! DRM 第 3 步（3a）：**只验证"能不能拿到 master、能不能读到 CRTC 状态"**。
//!
//! 这一步**不改任何显示状态**：拿到 master 之后只是读 `GETRESOURCES` /
//! `GETCRTC` / `GETCONNECTOR`，然后立刻释放。所以：
//! * 屏幕不会闪、分辨率不会变；
//! * 必须在**自己的 VT**（例如 `Ctrl+Alt+F3` 登录的那个）里跑，因为
//!   Xorg / 宿主合成器在 tty2 上占着 master —— 同一个 VT 里跑一定失败；
//! * 失败也只是打印一行错误，不影响任何东西。
//!
//! 跑法（在 tty3 里）：
//! ```text
//! cd ~/workspace/mojia && . scripts/env.sh
//! ./target/debug/examples/drm-master-probe
//! ```
//!
//! 它跑通之后，3b（真正做一次页翻转）才是安全的下一步。

use std::os::fd::AsFd;

use smithay::reexports::drm::{
    control::{connector::State as ConnectorState, crtc, Device as ControlDevice},
    Device as DrmDeviceTrait,
};

struct Card(std::fs::File);

impl AsFd for Card {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl DrmDeviceTrait for Card {}
impl ControlDevice for Card {}

fn main() {
    println!("== DRM master / CRTC 状态探针（只读，不改显示）==\n");

    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/dri/card1".to_string());
    let file = match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("✗ 打不开 {path}：{err}");
            eprintln!("  · 在 tty3 里跑时，当前会话应当是 active（登录后就是）");
            eprintln!("  · tty2 的桌面可能仍占着设备 ACL——切换 VT 后 logind 会重新授权");
            std::process::exit(1);
        }
    };
    let card = Card(file);

    // ---- 1) 能不能成为 master ----
    match card.acquire_master_lock() {
        Ok(()) => println!("✓ 拿到 DRM master（这个 VT 上没人占用设备）"),
        Err(err) => {
            eprintln!("✗ 拿不到 DRM master：{err}");
            eprintln!("  常见原因：还在 tty2（Xorg 占着），或者宿主合成器在跑");
            eprintln!("  这不是 bug——切到自己的 VT 再跑就行");
            std::process::exit(2);
        }
    }

    // ---- 2) 读资源（注意：master 状态下这些调用和普通查询一样安全）----
    let resources = match card.resource_handles() {
        Ok(resources) => resources,
        Err(err) => {
            eprintln!("✗ GETRESOURCES 失败：{err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };
    println!(
        "  资源：{} connector / {} CRTC / {} framebuffer",
        resources.connectors().len(),
        resources.crtcs().len(),
        resources.framebuffers().len()
    );

    for handle in resources.crtcs() {
        match card.get_crtc(*handle) {
            Ok(info) => println!(
                "  CRTC {:?}：当前 framebuffer {:?} · 位置 ({}, {})",
                info.handle(),
                info.framebuffer(),
                info.position().0,
                info.position().1
            ),
            Err(err) => println!("  CRTC {:?}：读不到（{err}）", handle),
        }
    }

    for handle in resources.connectors() {
        let Ok(info) = card.get_connector(*handle, false) else { continue };
        if info.state() != ConnectorState::Connected {
            continue;
        }
        let mode = info.modes().first().map(|mode| {
            format!("{}x{}@{}", mode.size().0, mode.size().1, mode.vrefresh())
        });
        println!(
            "  connector {:?}：已连接 · {} 个模式 · 首选 {} · 当前编码器 {:?}",
            info.interface(),
            info.modes().len(),
            mode.as_deref().unwrap_or("?"),
            info.current_encoder()
        );
    }

    // ---- 3) 立刻释放（不用等进程退出）----
    let _ = card.release_master_lock();
    println!("\n✓ master 已释放，显示状态没有被修改。");
    println!("下一步（3b）：用一块 dumb buffer 做一次 set_crtc + 页翻转，再恢复原状态。");

    // 显式保留一个 crtc 类型的引用，避免"未使用导入"警告（真实实现里会用到）
    let _: Option<crtc::Handle> = None;
}
