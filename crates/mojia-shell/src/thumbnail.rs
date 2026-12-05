//! 窗口缩略图：**向合成器要"这个窗口自己"的图**。
//!
//! ## 为什么不用 `wlr-screencopy`
//!
//! screencopy 的语义是"截屏幕上的某块区域"。用它做窗口缩略图有两个绕不过去的毛病：
//! 1. 窗口被别的窗口挡住 → 截到的是遮挡它的东西；
//! 2. Dock 的悬停预览浮层自己就画在窗口上方 → **截图里会套着上一张截图**
//!    （实测就是这样：预览里显示的是预览自己）。
//!
//! 所以改成走控制面：`Request::WindowThumbnail { id, width, height }`，
//! 合成器直接渲染该窗口的元素树（含 X11 服务端装饰），缩放后把 RGBA 传回来。
//!
//! ## 线程模型
//!
//! 这条链路是阻塞的（发请求 → 等服务一次往返），必须放在工作线程里：
//! GTK 主线程发请求 → 工作线程收发 → 结果经 `async_channel` 回主线程。
//!
//! 工作线程**自己连一条控制面 socket**：不复用主连接，免得和 GTK 那边抢读
//! （主连接上的消息由 `client.rs` 的线程消费）。代价是每条连接都会收到状态
//! 快照推送 —— 这里按消息类型过滤掉即可。

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::mpsc,
    thread,
};

use async_channel::Sender;
use serde::Deserialize;
use tracing::{debug, warn};

/// 一次缩略图请求
pub struct CaptureRequest {
    /// 要哪个窗口（合成器分配的那条窗口 id）
    pub window: u64,
    /// 期望的最大尺寸（等比缩到不超过它；合成器只缩不放）
    pub max_width: i32,
    pub max_height: i32,
    /// 结果回到哪里（GTK 主线程消费）
    pub reply: Sender<CapturedImage>,
}

/// 抓到的图（RGBA8，非预乘）
pub struct CapturedImage {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

/// 合成器推回来的缩略图消息（与 `mojia-comp/src/ipc.rs` 保持一致）
#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum ServerMessage {
    Thumbnail {
        id: u64,
        width: i32,
        height: i32,
        rgba: String,
    },
    #[serde(other)]
    Other,
}

/// 启动缩略图工作线程
pub fn spawn_worker(control_socket: PathBuf) -> mpsc::Sender<CaptureRequest> {
    let (sender, receiver) = mpsc::channel::<CaptureRequest>();

    thread::Builder::new()
        .name("mojia-thumbnail".into())
        .spawn(move || {
            let stream = match UnixStream::connect(&control_socket) {
                Ok(stream) => stream,
                Err(err) => {
                    // 合成器不在：直接退出，后面的请求会 send 失败
                    warn!(%err, path = %control_socket.display(), "缩略图线程连不上控制面，功能不可用");
                    return;
                }
            };
            let mut reader = match stream.try_clone() {
                Ok(clone) => BufReader::new(clone),
                Err(err) => {
                    warn!(%err, "缩略图线程复制 socket 失败");
                    return;
                }
            };
            let mut writer = stream;

            while let Ok(request) = receiver.recv() {
                let payload = format!(
                    "{{\"request\":\"window_thumbnail\",\"id\":{},\"width\":{},\"height\":{}}}\n",
                    request.window, request.max_width, request.max_height
                );
                if let Err(err) = writer.write_all(payload.as_bytes()) {
                    warn!(%err, "缩略图请求发送失败");
                    continue;
                }
                let _ = writer.flush();

                // 读到属于这个窗口的缩略图为止。中间会有状态快照推过来（每条连接都有），
                // 也可能是别的窗口的缩略图（连续悬停）—— 一律跳过。
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            debug!("控制面连接已断开");
                            return;
                        }
                        Ok(_) => {}
                        Err(err) => {
                            warn!(%err, "读控制面失败");
                            return;
                        }
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(message) = serde_json::from_str::<ServerMessage>(trimmed) else {
                        continue;
                    };
                    let ServerMessage::Thumbnail {
                        id,
                        width,
                        height,
                        rgba,
                    } = message
                    else {
                        continue;
                    };
                    if id != request.window {
                        continue;
                    }
                    use base64::Engine as _;
                    let Ok(pixels) = base64::engine::general_purpose::STANDARD.decode(rgba) else {
                        warn!(id, "缩略图像素解码失败");
                        continue;
                    };
                    let image = CapturedImage {
                        width,
                        height,
                        pixels,
                    };
                    let _ = request.reply.send_blocking(image);
                    break;
                }
            }
        })
        .ok();

    sender
}
