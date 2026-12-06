//! `ext-data-control-v1` / `zwlr-data-control-v1` 的最小客户端：**不要焦点也能读写剪贴板**。
//!
//! 为什么需要它：本机没装 `wl-clipboard`（`wl-copy` / `wl-paste`），而剪贴板这条路
//! 必须有客户端才能验证。这个程序和那两个工具做的事一样，只是小一号：
//!
//! ```text
//! # 当剪贴板源（等 5 秒，期间别的客户端能读到）
//! WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --copy-text "你好"
//!
//! # 读当前剪贴板
//! WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --paste-text
//! ```
//!
//! ## 两个协议都试
//!
//! `wl-clipboard` 2.2 起优先用 `ext-data-control-v1`，旧版只认
//! `zwlr-data-control-v1`。探针先试新标准，没有就退回老标准 —— 和合成器同时
//! 实现两套是对称的（一边挂掉也能单独定位）。

use std::{
    io::{Read, Write},
    os::fd::{AsFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_seat},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};

const MIME: &str = "text/plain;charset=utf-8";

#[derive(Clone)]
enum OfferRef {
    Ext(ExtDataControlOfferV1),
    Wlr(ZwlrDataControlOfferV1),
}

#[derive(Default)]
struct State {
    offer: Option<OfferRef>,
    mimes: Vec<String>,
    /// 当剪贴板源时，别人来要数据就把这段写过去
    payload: Option<String>,
    sent: bool,
}

pub fn run(copy: Option<String>, paste: bool) {
    let connection = Connection::connect_to_env().expect("连不上 Wayland");
    let (globals, mut queue) =
        registry_queue_init::<State>(&connection).expect("读取全局对象失败");
    let qh = queue.handle();

    // `MOJIA_CLIP_WLR=1` 强制走老标准：合成器同时实现两套，
    // 只测新标准的话老标准那条路永远没人跑过。
    let force_wlr = std::env::var("MOJIA_CLIP_WLR").map(|v| v == "1").unwrap_or(false);

    let mut state = State::default();
    let ext = if force_wlr {
        None
    } else {
        globals.bind::<ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()).ok()
    };
    let wlr = globals
        .bind::<ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ())
        .ok();
    let Ok(seat) = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=8, ()) else {
        println!("FAIL 没有 wl_seat");
        return;
    };

    if ext.is_none() && wlr.is_none() {
        println!("FAIL 合成器既没有 ext-data-control 也没有 wlr-data-control");
        return;
    }
    println!(
        "use: {}",
        if ext.is_some() {
            "ext-data-control-v1"
        } else {
            "zwlr-data-control-v1"
        }
    );

    let handles = Handles {
        ext: ext.as_ref(),
        wlr: wlr.as_ref(),
        seat: &seat,
    };

    if let Some(text) = copy {
        serve(&mut state, &connection, &mut queue, &handles, &qh, text);
    } else if paste {
        match read_clipboard(&mut state, &connection, &mut queue, &handles, &qh) {
            Some(text) => {
                println!("paste: {} bytes", text.len());
                print!("{text}");
                if !text.ends_with('\n') {
                    println!();
                }
            }
            None => println!("paste: 剪贴板是空的（或者对方没响应）"),
        }
    } else {
        println!("nothing to do（--copy-text <文本> 或 --paste-text）");
    }
}

/// 当剪贴板源：等别人来 `send`，把数据写进他给的 fd，最多等 5 秒。
/// 一次会话里所有协议句柄的打包（传参太多 clippy 会叫）
struct Handles<'a> {
    ext: Option<&'a ExtDataControlManagerV1>,
    wlr: Option<&'a ZwlrDataControlManagerV1>,
    seat: &'a wl_seat::WlSeat,
}

fn serve(
    state: &mut State,
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    handles: &Handles<'_>,
    qh: &QueueHandle<State>,
    text: String,
) {
    let (ext, wlr, seat) = (handles.ext, handles.wlr, handles.seat);
    state.payload = Some(text);

    // source / device 必须活到循环结束（drop 了就等于把剪贴板清空）
    let (ext_source, ext_device, wlr_source, wlr_device) = match (ext, wlr) {
        (Some(manager), _) => {
            let source = manager.create_data_source(qh, ());
            source.offer(MIME.to_string());
            let device = manager.get_data_device(seat, qh, ());
            device.set_selection(Some(&source));
            (Some(source), Some(device), None, None)
        }
        (None, Some(manager)) => {
            let source = manager.create_data_source(qh, ());
            source.offer(MIME.to_string());
            let device = manager.get_data_device(seat, qh, ());
            device.set_selection(Some(&source));
            (None, None, Some(source), Some(device))
        }
        (None, None) => return,
    };

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !state.sent {
        if queue.roundtrip(state).is_err() {
            break;
        }
        let _ = connection.flush();
    }
    println!(
        "{}",
        if state.sent {
            "copy: 对方已经取走数据"
        } else {
            "copy: 5 秒内没人来取（没有客户端读剪贴板？）"
        }
    );

    drop((ext_source, ext_device, wlr_source, wlr_device));
}

fn read_clipboard(
    state: &mut State,
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    handles: &Handles<'_>,
    qh: &QueueHandle<State>,
) -> Option<String> {
    let (ext, wlr, seat) = (handles.ext, handles.wlr, handles.seat);
    // `data_offer` 是在 get_data_device 之后异步来的，先收一轮
    let (ext_device, wlr_device) = match (ext, wlr) {
        (Some(manager), _) => (Some(manager.get_data_device(seat, qh, ())), None),
        (None, Some(manager)) => (None, Some(manager.get_data_device(seat, qh, ()))),
        (None, None) => return None,
    };
    let _ = queue.roundtrip(state);
    // 再收一轮：offer 的 mime 列表也在那里
    let _ = queue.roundtrip(state);

    let offer = state.offer.clone()?;
    if !state.mimes.is_empty() {
        println!("mimes: {}", state.mimes.join(", "));
    }

    let (write_end, read_end) = pipe();
    match &offer {
        OfferRef::Ext(offer) => offer.receive(MIME.to_string(), write_end.as_fd()),
        OfferRef::Wlr(offer) => offer.receive(MIME.to_string(), write_end.as_fd()),
    }
    let _ = connection.flush();
    // 关键：**关掉写端**（这里是 drop）之后读端才能读到 EOF，
    // 否则 `read_to_string` 会一直等。也要等对方把数据写完。
    drop(write_end);
    let _ = queue.roundtrip(state);
    let _ = connection.flush();

    let mut reader = std::fs::File::from(read_end);
    let mut text = String::new();
    reader.read_to_string(&mut text).ok()?;
    drop((ext_device, wlr_device));
    Some(text)
}

/// `pipe2`：返回 (写端, 读端)
fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0i32; 2];
    // SAFETY: pipe2 会往数组里写两个 fd
    let ok = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == 0;
    assert!(ok, "pipe2 失败");
    // SAFETY: 两个 fd 都非负，所有权转移给 OwnedFd
    let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    // SAFETY: 同上
    let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    (write, read)
}

// ---------------------------------------------------------------- Dispatch

impl Dispatch<ExtDataControlManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _manager: &ExtDataControlManagerV1,
        _event: <ExtDataControlManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State {
    wayland_client::event_created_child!(State, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _device: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                state.offer = Some(OfferRef::Ext(id));
                state.mimes.clear();
            }
            ext_data_control_device_v1::Event::Selection { id: None } => state.offer = None,
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        _offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.mimes.push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        _source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { mime_type, fd } = event {
            if mime_type == MIME {
                if let Some(payload) = state.payload.clone() {
                    let mut file = std::fs::File::from(fd);
                    let _ = file.write_all(payload.as_bytes());
                    state.sent = true;
                }
            }
        }
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _manager: &ZwlrDataControlManagerV1,
        _event: <ZwlrDataControlManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for State {
    wayland_client::event_created_child!(State, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _device: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.offer = Some(OfferRef::Wlr(id));
                state.mimes.clear();
            }
            zwlr_data_control_device_v1::Event::Selection { id: None } => state.offer = None,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for State {
    fn event(
        state: &mut Self,
        _offer: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.mimes.push(mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for State {
    fn event(
        state: &mut Self,
        _source: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_source_v1::Event::Send { mime_type, fd } = event {
            if mime_type == MIME {
                if let Some(payload) = state.payload.clone() {
                    let mut file = std::fs::File::from(fd);
                    let _ = file.write_all(payload.as_bytes());
                    state.sent = true;
                }
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _state: &mut Self,
        _seat: &wl_seat::WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}
