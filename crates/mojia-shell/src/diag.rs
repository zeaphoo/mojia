//! Shell 侧心跳：**主循环里的定时器到底还在不在跑**。
//!
//! 为什么要它：真机上出现过"桌面冻住"——合成器的心跳显示
//! `commits=6 frames=8` 都不再增长（客户端完全没提交）。但光看合成器侧分不清
//! 是"客户端主循环卡住"还是"客户端画了但不提交"。所以 Shell 自己每 10 秒报一次：
//!
//! ```text
//! INFO mojia_shell::diag: Shell 心跳 vitals=12 clock=2 monitors=1 panels=1 last_vitals="CPU 3% MEM 24%"
//! ```
//!
//! | 字段 | 卡住时的样子 | 说明 |
//! |---|---|---|
//! | `vitals` | 不涨 | GTK 主循环**被堵住了**（定时器都不跑） |
//! | `clock` | 不涨 | 同上（10 秒一次，别拿一次采样下结论） |
//! | `last_vitals` | 一直一样 | 定时器在跑但**内容没变** → 没触发重绘是正常的 |
//!
//! 三个一起看就能区分"主循环堵了"和"界面真的没变化"。

use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Mutex,
};

static VITALS: AtomicU64 = AtomicU64::new(0);
static CLOCK: AtomicU64 = AtomicU64::new(0);
static PANELS: AtomicUsize = AtomicUsize::new(0);
static MONITORS: AtomicUsize = AtomicUsize::new(0);
static LAST_VITALS: Mutex<String> = Mutex::new(String::new());
thread_local! {
    /// 面板状态探针（只可能在 GTK 主线程调用 —— 它们要读 gtk 窗口）
    static PANEL_PROBES: std::cell::RefCell<Vec<Box<dyn Fn() -> String>>> =
        std::cell::RefCell::new(Vec::new());
}
/// 主循环每 1 秒加一（由 glib 定时器驱动）：看门狗线程据此判断"主循环还活着吗"
static LOOP_BEATS: AtomicU64 = AtomicU64::new(0);
/// 当前正在执行的阶段（面包屑）：主循环卡住时告诉我们是**卡在哪个回调里**
static PHASE: Mutex<String> = Mutex::new(String::new());

/// 打一个面包屑：`diag::phase("vitals")`。卡住时看门狗会把它打出来。
pub fn phase(name: &str) {
    if let Ok(mut current) = PHASE.lock() {
        current.clear();
        current.push_str(name);
    }
}

fn current_phase() -> String {
    PHASE.lock().map(|phase| phase.clone()).unwrap_or_default()
}

/// 每次 vitals 采样（2 秒一次）
pub fn note_vitals(text: &str) {
    VITALS.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut last) = LAST_VITALS.lock() {
        last.clear();
        last.push_str(text);
    }
}

/// 每次时钟刷新（10 秒一次，除非开了显示秒）
pub fn note_clock() {
    CLOCK.fetch_add(1, Ordering::Relaxed);
}

/// 主循环起来之后调一次：报显示器/面板数量，并起 10 秒心跳。
/// 注册一个"面板状态探针"（GTK 侧尺寸/mapped），心跳里会打出来。
/// 只在主线程调用（探针里会碰 GTK）。
pub fn probe_panel(make: impl Fn() -> String + 'static) {
    PANEL_PROBES.with(|probes| probes.borrow_mut().push(Box::new(make)));
}

pub fn install(monitors: usize, panels: usize) {
    MONITORS.store(monitors, Ordering::Relaxed);
    PANELS.store(panels, Ordering::Relaxed);
    // 主循环心跳：1 秒一次（glib 定时器），看门狗在**另一个线程**里盯着。
    //
    // 为什么必须另开线程：主循环被堵住时，任何跑在主循环里的定时器都不会触发 ——
    // 用它们自己报"我卡住了"是自证的死循环。合成器那边（main.rs）也是同样的做法。
    crate::timers::forever(std::time::Duration::from_secs(1), || {
        LOOP_BEATS.fetch_add(1, Ordering::Relaxed);
        gtk::glib::ControlFlow::Continue
    });
    let started = std::time::Instant::now();
    std::thread::Builder::new()
        .name("mojia-shell-watchdog".into())
        .spawn(move || {
            let mut last_beats = LOOP_BEATS.load(Ordering::Relaxed);
            let mut last_change = std::time::Instant::now();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let beats = LOOP_BEATS.load(Ordering::Relaxed);
                if beats != last_beats {
                    last_beats = beats;
                    last_change = std::time::Instant::now();
                    continue;
                }
                let stalled_ms = last_change.elapsed().as_millis() as u64;
                // 3 秒没动 = 卡住（1 秒定时器 + 余量）
                if stalled_ms > 3000 && stalled_ms % 5000 < 1000 {
                    tracing::warn!(
                        stalled_ms,
                        phase = %current_phase(),
                        uptime_s = started.elapsed().as_secs(),
                        "Shell 主循环卡住了（phase 就是卡住的位置）"
                    );
                }
            }
        })
        .ok();

    crate::timers::forever(std::time::Duration::from_secs(10), || {
        let last = LAST_VITALS
            .lock()
            .map(|text| text.clone())
            .unwrap_or_default();
        // GTK 自己认为窗口多大 / mapped 没有：和合成器侧的 bookkeeping 是两回事
        let gtk: Vec<String> =
            PANEL_PROBES.with(|probes| probes.borrow().iter().map(|probe| probe()).collect());
        tracing::info!(
            vitals = VITALS.load(Ordering::Relaxed),
            clock = CLOCK.load(Ordering::Relaxed),
            monitors = MONITORS.load(Ordering::Relaxed),
            panels = PANELS.load(Ordering::Relaxed),
            gtk = %gtk.join(","),
            last_vitals = %last,
            "Shell 心跳"
        );
        gtk::glib::ControlFlow::Continue
    });
}
