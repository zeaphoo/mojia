//! `wlr-output-management` 的最小客户端：**列出输出、并真的改一次分辨率**。
//!
//! 为什么需要它：本机没装 `wlr-randr`，而合成器侧的 `zwlr_output_manager_v1`
//! 必须有个客户端才能验证。这个程序就干两件事：
//!
//! ```text
//! # 只列（画面上有什么分辨率、当前用哪个、位置/变换/缩放）
//! WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs
//!
//! # 改一次分辨率（走 apply，等 succeeded/failed）
//! WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs --set-mode 1280x720@60
//!
//! # 旋转 / 缩放
//! ... --outputs --set-transform 90
//! ... --outputs --set-scale 1.5
//! ```
//!
//! 输出 **ASCII only**（会跑在 VT 上，那边没有中文字形）。

use std::{fmt::Write as _, os::unix::io::AsFd};

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_output, wl_registry},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

/// 客户端要做的改动（`None` = 只列不改）
#[derive(Default, Clone)]
pub struct Request {
    /// `WxH` 或 `WxH@刷新率`
    pub mode: Option<String>,
    /// `90` / `180` / `270` / `flipped` ...
    pub transform: Option<String>,
    pub scale: Option<f64>,
}

#[derive(Default)]
struct HeadState {
    name: String,
    description: String,
    physical: (i32, i32),
    enabled: bool,
    modes: Vec<ModeState>,
    current_mode: Option<ZwlrOutputModeV1>,
    position: (i32, i32),
    transform: i32,
    scale: f64,
}

#[derive(Default)]
struct ModeState {
    object: Option<ZwlrOutputModeV1>,
    width: i32,
    height: i32,
    refresh: i32,
    preferred: bool,
}

#[derive(Default)]
struct State {
    heads: Vec<(ZwlrOutputHeadV1, HeadState)>,
    serial: u32,
    done: bool,
    result: Option<Result<(), String>>,
    manager: Option<ZwlrOutputManagerV1>,
}

pub fn run(request: Request) {
    let connection = Connection::connect_to_env().expect("连不上 Wayland");
    let (globals, mut queue) = registry_queue_init::<State>(&connection).expect("读取全局对象失败");
    let qh = queue.handle();

    let Some(manager) = globals.bind::<ZwlrOutputManagerV1, _, _>(&qh, 1..=4, ()).ok() else {
        println!("FAIL 这个合成器没有 zwlr_output_manager_v1（没实现 output-management）");
        std::process::exit(2);
    };
    let mut state = State {
        manager: Some(manager),
        ..Default::default()
    };

    // 等到 `done`（协议保证 done 之前的状态是一整份快照）
    // 注意：这里必须用 `poll_dispatch`（带超时）。`blocking_dispatch` 在没有事件时
    // 会**永远阻塞**，写在旁边的 deadline 永远轮不到检查 —— 客户端就这么挂死过。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !state.done {
        pump(&connection, &mut queue, &mut state, std::time::Duration::from_millis(100));
        if std::time::Instant::now() > deadline {
            println!("FAIL 3 秒内没等到 manager.done");
            std::process::exit(2);
        }
    }

    println!("serial = {}", state.serial);
    let mut lines = String::new();
    for (index, (_head, info)) in state.heads.iter().enumerate() {
        let _ = writeln!(
            lines,
            "[{}] {} ({}) phys {}x{}mm enabled={} pos=({}, {}) transform={} scale={:.2}",
            index,
            info.name,
            info.description,
            info.physical.0,
            info.physical.1,
            info.enabled,
            info.position.0,
            info.position.1,
            transform_name(info.transform),
            info.scale
        );
        let current = info.current_mode.as_ref().and_then(|object| {
            info.modes
                .iter()
                .find(|mode| mode.object.as_ref() == Some(object))
        });
        if let Some(mode) = current {
            let _ = writeln!(
                lines,
                "    current: {}x{}@{:.3}Hz",
                mode.width,
                mode.height,
                f64::from(mode.refresh) / 1000.0
            );
        }
        for mode in &info.modes {
            let _ = writeln!(
                lines,
                "    mode: {}x{}@{:.3}Hz{}",
                mode.width,
                mode.height,
                f64::from(mode.refresh) / 1000.0,
                if mode.preferred { " (preferred)" } else { "" }
            );
        }
    }
    print!("{lines}");

    let (target, info) = match state
        .heads
        .iter()
        .find(|(_, info)| info.enabled)
        .or_else(|| state.heads.first())
    {
        Some(item) => item,
        None => {
            println!("FAIL 合成器没发任何 head（输出没接上？）");
            std::process::exit(2);
        }
    };

    if request.mode.is_none() && request.transform.is_none() && request.scale.is_none() {
        return;
    }

    // ---- 建配置：把**所有** head 都显式 enable_head 一遍 ----
    // 协议要求 apply 时每个当前启用的头都得出现在配置里，否则会回 failed。
    let manager = state.manager.clone().expect("manager 丢了");
    let config = manager.create_configuration(state.serial, &qh, ());
    let mut head_objects: Vec<(ZwlrOutputHeadV1, ZwlrOutputConfigurationHeadV1)> = Vec::new();
    for (head, _) in &state.heads {
        let config_head = config.enable_head(head, &qh, ());
        head_objects.push((ZwlrOutputHeadV1::clone(head), config_head));
    }

    let Some((_, config_head)) = head_objects.iter().find(|(head, _)| head == target) else {
        println!("FAIL 找不到要改的那个头");
        std::process::exit(2);
    };

    if let Some(spec) = &request.mode {
        match parse_mode(spec) {
            Ok((width, height, refresh)) => {
                // 优先用官方模式对象（客户端不该自己编尺寸）；没有就退回 custom
                let found = info.modes.iter().find(|mode| {
                    mode.width == width
                        && mode.height == height
                        && (refresh == 0 || mode.refresh == refresh)
                });
                match found.and_then(|mode| mode.object.as_ref()) {
                    Some(object) => {
                        config_head.set_mode(object);
                        println!("-> set_mode {width}x{height}@{}", refresh);
                    }
                    None => {
                        config_head.set_custom_mode(width, height, refresh);
                        println!("-> set_custom_mode {width}x{height}@{refresh}");
                    }
                }
            }
            Err(err) => {
                println!("FAIL {err}");
                std::process::exit(2);
            }
        }
    }
    if let Some(name) = &request.transform {
        let value = match transform_value(name) {
            Some(value) => value,
            None => {
                println!("FAIL 不认识的 transform：{name}");
                std::process::exit(2);
            }
        };
        config_head.set_transform(value);
        println!("-> set_transform {name}");
    }
    if let Some(scale) = request.scale {
        config_head.set_scale(scale);
        println!("-> set_scale {scale}");
    }

    // 先 test（不落地）再 apply：和真实客户端一个路子，也能顺便验证 test 分支
    config.test();
    let _ = wait_for_result(&connection, &mut queue, &mut state, std::time::Duration::from_secs(2));
    match &state.result {
        Some(Ok(())) => println!("test: OK"),
        Some(Err(err)) => {
            println!("test: FAILED {err}");
            std::process::exit(1);
        }
        None => println!("test: 没有回应（合成器没实现 test？）"),
    }
    state.result = None;

    config.apply();
    if !wait_for_result(&connection, &mut queue, &mut state, std::time::Duration::from_secs(3)) {
        println!("apply: 3 秒内没有回应");
        std::process::exit(1);
    }
    match state.result.take() {
        Some(Ok(())) => println!("apply: OK"),
        Some(Err(err)) => {
            println!("apply: FAILED {err}");
            std::process::exit(1);
        }
        None => println!("apply: 没有回应"),
    }

    // apply 之后合成器会广播新状态 + 新 serial：再读一遍确认真的改了
    state.done = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !state.done && std::time::Instant::now() < deadline {
        pump(&connection, &mut queue, &mut state, std::time::Duration::from_millis(100));
    }
    for (_, info) in &state.heads {
        if let Some(mode) = info.current_mode.as_ref().and_then(|object| {
            info.modes
                .iter()
                .find(|mode| mode.object.as_ref() == Some(object))
        }) {
            println!(
                "after: {} current {}x{}@{:.3}Hz transform={} scale={:.2}",
                info.name,
                mode.width,
                mode.height,
                f64::from(mode.refresh) / 1000.0,
                transform_name(info.transform),
                info.scale
            );
        }
    }
}

/// 等 `succeeded`/`failed`（带超时；**不能**用 blocking_dispatch，见上面的注释）
fn wait_for_result(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    timeout: std::time::Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while state.result.is_none() {
        if std::time::Instant::now() > deadline {
            return false;
        }
        pump(connection, queue, state, std::time::Duration::from_millis(100));
    }
    true
}

/// 等一小会儿并派发事件。**不是** `blocking_dispatch`：那个在没有事件时会永久阻塞，
/// 客户端就这么挂死过一次（写在旁边的 deadline 永远轮不到检查）。
///
/// wayland-client 0.31 没有同步版的 `poll_dispatch`，所以自己 `poll(2)` 一下 socket，
/// fd 可读了再 `blocking_dispatch`（这时它一定不会阻塞）。
fn pump(
    connection: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    timeout: std::time::Duration,
) -> bool {
    use std::os::unix::io::AsRawFd;
    let _ = connection.flush();
    let _ = queue.dispatch_pending(state);
    let fd = connection.as_fd().as_raw_fd();
    let mut poll_fd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = i32::try_from(timeout.as_millis()).unwrap_or(100);
    // SAFETY: 一个合法的 pollfd 数组，长度 1
    let ready = unsafe { libc::poll(&mut poll_fd, 1, millis) };
    if ready > 0 {
        let _ = queue.blocking_dispatch(state);
        return true;
    }
    false
}

/// `1280x720` / `1280x720@60` / `1920x1080@59.94`（刷新率单位 Hz）
fn parse_mode(spec: &str) -> Result<(i32, i32, i32), String> {
    let (size, refresh) = match spec.split_once('@') {
        Some((size, refresh)) => (size, Some(refresh)),
        None => (spec, None),
    };
    let (width, height) = size
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("模式写法不对：{spec}（要 WxH 或 WxH@Hz）"))?;
    let width: i32 = width.parse().map_err(|_| format!("宽度不是数字：{width}"))?;
    let height: i32 = height.parse().map_err(|_| format!("高度不是数字：{height}"))?;
    let refresh = match refresh {
        Some(value) => {
            let hz: f64 = value.parse().map_err(|_| format!("刷新率不是数字：{value}"))?;
            // 协议里是 mHz
            (hz * 1000.0).round() as i32
        }
        None => 0,
    };
    Ok((width, height, refresh))
}

fn transform_name(value: i32) -> &'static str {
    match value {
        1 => "90",
        2 => "180",
        3 => "270",
        4 => "flipped",
        5 => "flipped90",
        6 => "flipped180",
        7 => "flipped270",
        _ => "normal",
    }
}

fn transform_value(name: &str) -> Option<wl_output::Transform> {
    Some(match name {
        "normal" | "0" => wl_output::Transform::Normal,
        "90" | "1" => wl_output::Transform::_90,
        "180" | "2" => wl_output::Transform::_180,
        "270" | "3" => wl_output::Transform::_270,
        "flipped" | "4" => wl_output::Transform::Flipped,
        "flipped90" | "5" => wl_output::Transform::Flipped90,
        "flipped180" | "6" => wl_output::Transform::Flipped180,
        "flipped270" | "7" => wl_output::Transform::Flipped270,
        _ => return None,
    })
}

// ---------------------------------------------------------------- Dispatch

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    // `head` 事件里带 new_id：不声明就会 panic（"Missing event_created_child specialization"）
    wayland_client::event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _manager: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => {
                state.heads.push((head, HeadState::default()));
                let _ = qh;
            }
            zwlr_output_manager_v1::Event::Done { serial } => {
                state.serial = serial;
                state.done = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    wayland_client::event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);

    fn event(
        state: &mut Self,
        head: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some((_, info)) = state.heads.iter_mut().find(|(item, _)| item == head) else {
            return;
        };
        match event {
            zwlr_output_head_v1::Event::Name { name } => info.name = name,
            zwlr_output_head_v1::Event::Description { description } => {
                info.description = description;
            }
            zwlr_output_head_v1::Event::PhysicalSize { width, height } => {
                info.physical = (width, height);
            }
            zwlr_output_head_v1::Event::Mode { mode } => {
                info.modes.push(ModeState {
                    object: Some(mode),
                    ..Default::default()
                });
            }
            zwlr_output_head_v1::Event::Enabled { enabled } => info.enabled = enabled != 0,
            zwlr_output_head_v1::Event::CurrentMode { mode } => info.current_mode = Some(mode),
            zwlr_output_head_v1::Event::Position { x, y } => info.position = (x, y),
            zwlr_output_head_v1::Event::Transform { transform } => {
                info.transform = transform.into_result().map(transform_code).unwrap_or(0);
            }
            zwlr_output_head_v1::Event::Scale { scale } => info.scale = scale,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        mode: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .heads
            .iter_mut()
            .flat_map(|(_, info)| info.modes.iter_mut())
            .find(|entry| entry.object.as_ref() == Some(mode))
        else {
            return;
        };
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => {
                entry.width = width;
                entry.height = height;
            }
            zwlr_output_mode_v1::Event::Refresh { refresh } => entry.refresh = refresh,
            zwlr_output_mode_v1::Event::Preferred => entry.preferred = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        _config: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_configuration_v1::Event::Succeeded => state.result = Some(Ok(())),
            zwlr_output_configuration_v1::Event::Failed => {
                state.result = Some(Err("合成器拒绝了这个配置".into()))
            }
            zwlr_output_configuration_v1::Event::Cancelled => {
                state.result = Some(Err("配置被取消（serial 过期）".into()))
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, ()> for State {
    fn event(
        _state: &mut Self,
        _head: &ZwlrOutputConfigurationHeadV1,
        _event: zwlr_output_configuration_head_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

fn transform_code(transform: wl_output::Transform) -> i32 {
    match transform {
        wl_output::Transform::Normal => 0,
        wl_output::Transform::_90 => 1,
        wl_output::Transform::_180 => 2,
        wl_output::Transform::_270 => 3,
        wl_output::Transform::Flipped => 4,
        wl_output::Transform::Flipped90 => 5,
        wl_output::Transform::Flipped180 => 6,
        wl_output::Transform::Flipped270 => 7,
        _ => 0,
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
