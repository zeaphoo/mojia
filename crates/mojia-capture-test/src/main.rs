//! 截图（`wlr-screencopy`）的最小测试客户端。
//!
//! 为什么需要它：本机没装 `grim`，而合成器侧的截图实现必须有个客户端才能验证。
//! 这个程序只做一件事：连上合成器 → 截整个输出 → 写成 PPM（不用额外依赖）。
//!
//! 用法：
//! ```text
//! WAYLAND_DISPLAY=mojia-0 cargo run -p mojia-capture-test -- /tmp/shot.ppm
//! ```

use std::{
    os::unix::io::AsFd,
    time::{Duration, Instant},
};

use memmap2::MmapMut;
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};


fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("MOJIA_DEBUG").unwrap_or_else(|_| "warn".into()),
        )
        .init();

    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/mojia-capture.ppm".to_string());

    let connection = Connection::connect_to_env().expect("连不上 Wayland");
    let (globals, mut queue) =
        registry_queue_init::<State>(&connection).expect("读取全局对象失败");
    let qh = queue.handle();

    let mut state = State {
        shm: globals.bind(&qh, 1..=1, ()).expect("没有 wl_shm"),
        output: None,
        manager: None,
        frame: None,
        info: None,
        buffer: None,
        ready: false,
        failed: false,
    };

    // 找 wl_output 和 screencopy manager
    globals
        .contents()
        .with_list(|list| {
            for global in list {
                match global.interface.as_str() {
                    "wl_output" if state.output.is_none() => {
                        let output = globals.registry().bind::<wl_output::WlOutput, _, _>(
                            global.name,
                            global.version.min(4),
                            &qh,
                            (),
                        );
                        state.output = Some(output);
                    }
                    "zwlr_screencopy_manager_v1" => {
                        let manager = globals
                            .registry()
                            .bind::<ZwlrScreencopyManagerV1, _, _>(
                                global.name,
                                global.version.min(3),
                                &qh,
                                (),
                            );
                        state.manager = Some(manager);
                    }
                    _ => {}
                }
            }
        });

    let output = state.output.clone().expect("没有 wl_output");
    let manager = state.manager.clone().expect("合成器没提供 wlr-screencopy");

    // 可选：--region x y w h（输出逻辑坐标）
    let args: Vec<String> = std::env::args().collect();
    let frame = if let Some(pos) = args.iter().position(|arg| arg == "--region") {
        let nums: Vec<i32> = args[pos + 1..]
            .iter()
            .take(4)
            .filter_map(|value| value.parse().ok())
            .collect();
        assert_eq!(nums.len(), 4, "用法：--region x y w h");
        manager.capture_output_region(0, &output, nums[0], nums[1], nums[2], nums[3], &qh, ())
    } else {
        manager.capture_output(0, &output, &qh, ())
    };
    state.frame = Some(frame);

    // 等第一批事件：frame 的 buffer 事件会告诉我们尺寸/格式，然后我们才建 buffer
    queue.roundtrip(&mut state).expect("roundtrip 失败");
    let info = state.info.clone().expect("没收到 buffer 事件");

    // 建 shm buffer
    let (buffer, mmap) = create_buffer(&state.shm, &qh, info.width, info.height);
    state.buffer = Some(mmap);

    let Some(frame) = state.frame.clone() else {
        panic!("frame 没了");
    };

    // 先把 buffer 发过去，再等 ready
    frame.copy(&buffer);
    connection.flush().expect("flush 失败");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !state.ready && !state.failed && Instant::now() < deadline {
        queue
            .blocking_dispatch(&mut state)
            .expect("等 ready 时出错");
    }

    if state.failed {
        eprintln!("合成器回了 failed");
        std::process::exit(2);
    }
    if !state.ready {
        eprintln!("等 ready 超时");
        std::process::exit(3);
    }

    // 写 PPM（P6，RGB）
    let mmap = state.buffer.as_ref().unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(format!("P6\n{} {}\n255\n", info.width, info.height).as_bytes());
    for y in 0..info.height as usize {
        let row = y * info.stride as usize;
        for x in 0..info.width as usize {
            let px = row + x * 4;
            // Argb8888（小端字节序是 B,G,R,A）
            out.push(mmap[px + 2]);
            out.push(mmap[px + 1]);
            out.push(mmap[px]);
        }
    }
    std::fs::write(&path, &out).expect("写文件失败");
    println!(
        "已保存 {} ({}x{}, stride {})",
        path, info.width, info.height, info.stride
    );

    frame.destroy();
    manager.destroy();
}

#[derive(Clone, Debug)]
struct BufferInfo {
    width: u32,
    height: u32,
    stride: u32,
}

struct State {
    shm: wl_shm::WlShm,
    output: Option<wl_output::WlOutput>,
    manager: Option<ZwlrScreencopyManagerV1>,
    frame: Option<ZwlrScreencopyFrameV1>,
    info: Option<BufferInfo>,
    buffer: Option<MmapMut>,
    ready: bool,
    failed: bool,
}

fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    width: u32,
    height: u32,
) -> (wl_buffer::WlBuffer, MmapMut) {
    let stride = width * 4;
    let size = (stride * height) as usize;

    // 用 memfd 当 shm 后端
    let fd = unsafe { libc::memfd_create(c"mojia-capture".as_ptr() as *const _, libc::MFD_CLOEXEC) };
    assert!(fd >= 0, "memfd_create 失败");
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(size as u64).expect("设置大小失败");

    let mmap = unsafe { MmapMut::map_mut(&file).expect("mmap 失败") };

    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        stride as i32,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();
    (buffer, mmap)
}

use std::os::fd::FromRawFd;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                println!("frame buffer 事件：{width}x{height} stride {stride} format {format:?}");
                state.info = Some(BufferInfo {
                    width,
                    height,
                    stride,
                });
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                println!("flags: {flags:?}");
            }
            zwlr_screencopy_frame_v1::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                println!("ready: {tv_sec_hi}.{tv_sec_lo} + {tv_nsec}ns");
                state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.failed = true;
            }
            _ => {}
        }
    }
}
