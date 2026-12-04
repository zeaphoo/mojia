//! DRM step 3b: take over one CRTC, do real page flips, then give it back.
//!
//! IMPORTANT: output is **ASCII only**. The Linux console font has no CJK glyphs,
//! so Chinese text on tty3 turns into "?????" (we learned this the hard way).
//!
//! What it does (about 4 seconds of screen time):
//!   1. open /dev/dri/card1, acquire DRM master
//!   2. find the connected connector, its encoder + CRTC, and the preferred mode
//!   3. create two dumb buffers (red / green), add framebuffers for them
//!   4. set_crtc() to red  -> proves modeset works from our own fd
//!   5. page_flip() to green, then back to red -> proves page flip works
//!   6. set_crtc(crtc, None) -> give the output back, release master, exit
//!
//! Run it on your own VT (Ctrl+Alt+F3, logged in as your user):
//!   cd ~/workspace/mojia && . scripts/env.sh
//!   ./target/debug/examples/drm-flip
//!
//! If anything looks wrong: press Ctrl+Alt+F2. The kernel handles VT switching
//! and X will reprogram the CRTC, so the desktop comes back.
//!
//! Not done here on purpose: vblank event waiting (we sleep instead), damage
//! tracking, multiple CRTCs, cursor plane, atomic commits. This is a smoke test.

use std::os::fd::AsFd;
use std::time::Duration;

use smithay::reexports::drm::{
    buffer::DrmFourcc,
    control::{
        connector::State as ConnectorState, crtc, Device as ControlDevice, PageFlipFlags,
    },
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
    println!("== DRM page-flip smoke test (needs one VT of its own) ==\n");

    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/dri/card1".to_string());
    let file = match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("FAIL: cannot open {path}: {err}");
            std::process::exit(1);
        }
    };
    let card = Card(file);

    if let Err(err) = card.acquire_master_lock() {
        eprintln!("FAIL: cannot become DRM master: {err}");
        eprintln!("  (still on the desktop VT? switch to your own VT first)");
        std::process::exit(2);
    }
    println!("OK   DRM master acquired");

    let resources = match card.resource_handles() {
        Ok(resources) => resources,
        Err(err) => {
            eprintln!("FAIL: GETRESOURCES: {err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };

    // ---- find a connected connector + its CRTC + preferred mode ----
    let Some((connector_handle, connector, mode, crtc_handle)) =
        find_output(&card, resources.connectors(), resources.crtcs())
    else {
        eprintln!("FAIL: no connected output found");
        let _ = card.release_master_lock();
        std::process::exit(1);
    };
    println!(
        "OK   output: connector {:?} -> crtc {:?} @ {}x{}@{}",
        connector.interface(),
        crtc_handle,
        mode.size().0,
        mode.size().1,
        mode.vrefresh()
    );

    let (width, height) = mode.size();
    // ---- two dumb buffers: red and green ----
    let mut red = match card.create_dumb_buffer(
        (u32::from(width), u32::from(height)),
        DrmFourcc::Xrgb8888,
        32,
    ) {
        Ok(buffer) => buffer,
        Err(err) => {
            eprintln!("FAIL: cannot create dumb buffer: {err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };
    let mut green = match card.create_dumb_buffer(
        (u32::from(width), u32::from(height)),
        DrmFourcc::Xrgb8888,
        32,
    ) {
        Ok(buffer) => buffer,
        Err(err) => {
            eprintln!("FAIL: cannot create dumb buffer: {err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };
    if let Err(err) = fill(&card, &mut red, [0x00, 0x00, 0xff, 0x00]) {
        // XRGB8888 little endian: B,G,R,X
        eprintln!("FAIL: cannot map/fill red buffer: {err}");
        let _ = card.release_master_lock();
        std::process::exit(1);
    }
    if let Err(err) = fill(&card, &mut green, [0x00, 0xff, 0x00, 0x00]) {
        eprintln!("FAIL: cannot map/fill green buffer: {err}");
        let _ = card.release_master_lock();
        std::process::exit(1);
    }
    println!("OK   two dumb buffers ready ({width}x{height}, XRGB8888)");

    let red_fb = match card.add_framebuffer(&red, 24, 32) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("FAIL: add_framebuffer(red): {err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };
    let green_fb = match card.add_framebuffer(&green, 24, 32) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("FAIL: add_framebuffer(green): {err}");
            let _ = card.release_master_lock();
            std::process::exit(1);
        }
    };
    println!("OK   framebuffers: red={red_fb:?} green={green_fb:?}");

    // ---- 1) modeset: screen should turn red ----
    if let Err(err) =
        card.set_crtc(crtc_handle, Some(red_fb), (0, 0), &[connector_handle], Some(mode))
    {
        eprintln!("FAIL: set_crtc (modeset to red): {err}");
        let _ = card.release_master_lock();
        std::process::exit(1);
    }
    println!("OK   set_crtc done -> the screen should be RED now");
    std::thread::sleep(Duration::from_millis(1200));

    // ---- 2) page flips: red -> green -> red ----
    // A real compositor waits for vblank events; for a smoke test sleeping is enough.
    for (target, name) in [(green_fb, "GREEN"), (red_fb, "RED")] {
        match card.page_flip(crtc_handle, target, PageFlipFlags::empty(), None) {
            Ok(()) => println!("OK   page_flip -> {name}"),
            Err(err) => {
                eprintln!("FAIL: page_flip -> {name}: {err}");
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(1200));
    }

    // ---- 3) give the output back ----
    // We cannot restore the framebuffer that X created (framebuffers are per-client),
    // so we simply turn the CRTC off; fbcon / X will reprogram it afterwards.
    match card.set_crtc(crtc_handle, None, (0, 0), &[], None) {
        Ok(()) => println!("OK   CRTC turned off, display handed back"),
        Err(err) => eprintln!("WARN: could not turn the CRTC off: {err}"),
    }

    let _ = card.destroy_framebuffer(red_fb);
    let _ = card.destroy_framebuffer(green_fb);
    let _ = card.release_master_lock();
    println!("\nDONE. Press Ctrl+Alt+F2 to go back to the desktop.");
}

/// Fill a dumb buffer with a solid 4-byte pattern.
fn fill(
    card: &Card,
    buffer: &mut smithay::reexports::drm::control::dumbbuffer::DumbBuffer,
    pattern: [u8; 4],
) -> std::io::Result<()> {
    let mut mapping = card.map_dumb_buffer(buffer)?;
    for pixel in mapping.chunks_exact_mut(4) {
        pixel.copy_from_slice(&pattern);
    }
    Ok(())
}

/// Pick the first connected connector, its CRTC (via the current encoder, else any
/// CRTC that is currently driving it), and its preferred mode.
fn find_output(
    card: &Card,
    connectors: &[smithay::reexports::drm::control::connector::Handle],
    crtcs: &[crtc::Handle],
) -> Option<(
    smithay::reexports::drm::control::connector::Handle,
    smithay::reexports::drm::control::connector::Info,
    smithay::reexports::drm::control::Mode,
    crtc::Handle,
)> {
    for handle in connectors {
        let Ok(info) = card.get_connector(*handle, false) else { continue };
        if info.state() != ConnectorState::Connected {
            continue;
        }
        let mode = info.modes().first().copied()?;
        // Prefer the CRTC the encoder is currently bound to.
        let current = info
            .current_encoder()
            .and_then(|encoder| card.get_encoder(encoder).ok())
            .and_then(|encoder| encoder.crtc());
        let crtc_handle = match current {
            Some(handle) => handle,
            None => *crtcs.first()?,
        };
        return Some((*handle, info, mode, crtc_handle));
    }
    None
}
