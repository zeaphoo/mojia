//! 后台线程：**显示路径与后台工作分开**。
//!
//! ## 为什么是两条线程
//!
//! `Open`（用户正在看的那张）绝不能被预载/缩略图挡住：一张 24MP 图解码要 320 ms，
//! 如果预载和它排在同一条队列里，用户按 `→` 时就要多等一整个预载。
//! 所以：
//!
//! | 线程 | 干什么 | 队列策略 |
//! |---|---|---|
//! | `open` | `Open`（解码 + 生成 LOD） | 只留最新一个（连按十次 `→` 只解最后一张） |
//! | `background` | `Peek`（相邻预载）+ `Thumb`（胶片条） | `Peek` 优先；`Thumb` 逆序（用户刚滚到的先做） |
//!
//! 结果全部走 `async_channel` 回主线程，工作线程绝不碰 GTK 对象。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::thread;

use mojia_image_core::decode;
use mojia_image_core::Raster;

use crate::artwork::{self, Artwork};

/// 主线程收到的事件。
#[derive(Debug)]
pub enum LoadEvent {
    /// 当前图（全分辨率 + LOD）就绪。
    Opened {
        generation: u64,
        artwork: Box<Artwork>,
    },
    OpenFailed {
        generation: u64,
        path: PathBuf,
        message: String,
    },
    /// 相邻图的小尺寸预览就绪（翻页时可以立刻显示）。
    Peeked {
        path: PathBuf,
        artwork: Box<Artwork>,
    },
    /// 胶片条缩略图就绪（非预乘 RGBA，直接能进 `GdkTexture`）。
    Thumbed { path: PathBuf, raster: Raster },
    /// 后台任务失败：只记日志，不打扰用户。
    BackgroundFailed { path: PathBuf, message: String },
}

enum Job {
    Open {
        generation: u64,
        path: PathBuf,
        min_long_edge: u32,
    },
    Peek {
        path: PathBuf,
        max_long_edge: u32,
    },
    Thumb {
        path: PathBuf,
        max_long_edge: u32,
    },
}

pub struct Loader {
    open_jobs: async_channel::Sender<Job>,
    background_jobs: async_channel::Sender<Job>,
    events: async_channel::Receiver<LoadEvent>,
}

impl Loader {
    pub fn new() -> Self {
        let (open_tx, open_rx) = async_channel::unbounded::<Job>();
        let (bg_tx, bg_rx) = async_channel::unbounded::<Job>();
        let (event_tx, event_rx) = async_channel::unbounded::<LoadEvent>();

        let tx = event_tx.clone();
        thread::Builder::new()
            .name("mojia-viewer-open".into())
            .spawn(move || open_worker(open_rx, tx))
            .expect("起 open 线程");

        let tx = event_tx;
        thread::Builder::new()
            .name("mojia-viewer-background".into())
            .spawn(move || background_worker(bg_rx, tx))
            .expect("起 background 线程");

        Self {
            open_jobs: open_tx,
            background_jobs: bg_tx,
            events: event_rx,
        }
    }

    /// 打开（这是"用户正在看"的那张，走 open 线程）。
    pub fn open(&self, generation: u64, path: PathBuf, min_long_edge: u32) {
        let job = Job::Open {
            generation,
            path,
            min_long_edge,
        };
        if self.open_jobs.send_blocking(job).is_err() {
            tracing::warn!("open 线程已退出");
        }
    }

    /// 相邻预载（只做小尺寸，翻页时先顶上）。
    pub fn peek(&self, path: PathBuf, max_long_edge: u32) {
        let _ = self.background_jobs.send_blocking(Job::Peek {
            path,
            max_long_edge,
        });
    }

    /// 胶片条缩略图（可以慢慢来，也可以被后来的请求挤掉）。
    pub fn thumb(&self, path: PathBuf, max_long_edge: u32) {
        let _ = self.background_jobs.send_blocking(Job::Thumb {
            path,
            max_long_edge,
        });
    }

    pub fn events(&self) -> async_channel::Receiver<LoadEvent> {
        self.events.clone()
    }
}

fn open_worker(jobs: async_channel::Receiver<Job>, events: async_channel::Sender<LoadEvent>) {
    while let Ok(mut job) = jobs.recv_blocking() {
        // 合并：被大图卡住期间新来的打开请求里，只有最后一个还值得做
        while let Ok(newer) = jobs.try_recv() {
            if let Job::Open { generation, .. } = job {
                tracing::debug!(generation, "跳过已过期的打开请求");
            }
            job = newer;
        }
        let Job::Open {
            generation,
            path,
            min_long_edge,
        } = job
        else {
            continue;
        };
        let event = match decode::load(&path) {
            Ok(loaded) => {
                let artwork = artwork::prepare(loaded.media, loaded.raster, min_long_edge);
                LoadEvent::Opened {
                    generation,
                    artwork: Box::new(artwork),
                }
            }
            Err(err) => LoadEvent::OpenFailed {
                generation,
                path,
                message: err.to_string(),
            },
        };
        if events.send_blocking(event).is_err() {
            break; // 主线程走了
        }
    }
}

fn background_worker(jobs: async_channel::Receiver<Job>, events: async_channel::Sender<LoadEvent>) {
    let mut pending: VecDeque<Job> = VecDeque::new();
    loop {
        // 先把排队的都收下来（只留最新的 Peek；Thumb 逆序处理）
        if pending.is_empty() {
            match jobs.recv_blocking() {
                Ok(job) => pending.push_back(job),
                Err(_) => return,
            }
        }
        while let Ok(job) = jobs.try_recv() {
            pending.push_back(job);
        }
        let Some(job) = take_next(&mut pending) else {
            continue;
        };
        let event = match job {
            Job::Peek {
                path,
                max_long_edge,
            } => match decode::load(&path) {
                Ok(loaded) => {
                    let artwork =
                        artwork::prepare_preview(loaded.media, loaded.raster, max_long_edge);
                    LoadEvent::Peeked {
                        path,
                        artwork: Box::new(artwork),
                    }
                }
                Err(err) => LoadEvent::BackgroundFailed {
                    path,
                    message: err.to_string(),
                },
            },
            Job::Thumb {
                path,
                max_long_edge,
            } => match thumb_raster(&path, max_long_edge) {
                Ok(raster) => LoadEvent::Thumbed { path, raster },
                Err(err) => LoadEvent::BackgroundFailed { path, message: err },
            },
            Job::Open { .. } => continue,
        };
        if events.send_blocking(event).is_err() {
            return;
        }
    }
}

/// 后台队列的取件策略：`Peek` 一律优先（翻页要快），`Thumb` 从**队尾**取
/// （用户刚滚到的那几张是最后进来的，先做它们）。
fn take_next(pending: &mut VecDeque<Job>) -> Option<Job> {
    if let Some(index) = pending
        .iter()
        .rposition(|job| matches!(job, Job::Peek { .. }))
    {
        return pending.remove(index);
    }
    pending.pop_back()
}

fn thumb_raster(path: &std::path::Path, max_long_edge: u32) -> Result<Raster, String> {
    // 解码（`decode::load` 已经把 EXIF 朝向烧进像素），再缩到缩略图尺寸
    let loaded = decode::load(path).map_err(|err| err.to_string())?;
    loaded
        .raster
        .scaled_to_long_edge(max_long_edge)
        .map_err(|err| err.to_string())
}
