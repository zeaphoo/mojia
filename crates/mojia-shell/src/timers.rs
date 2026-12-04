//! 定时器的小工具。
//!
//! 存在的理由只有一个坑：glib 的 `timeout_add_local` 返回 `SourceId`，而
//! **`SourceId` 被 drop 时会移除这个 source**。所以
//!
//! ```ignore
//! glib::timeout_add_local(Duration::from_secs(2), move || { ...; ControlFlow::Continue });
//! ```
//!
//! 这行代码实际上什么都不会发生——返回值当场被丢掉，定时器立刻被移除。
//! Shell 里时钟（`panel.rs`）保存了 `SourceId` 所以一直在走，而心跳更新的 CPU/内存
//! （`vitals.rs`）、夜灯、锁屏计时、空闲抑制等全都"注册了但从来不触发"
//! （实测：vitals 的数字一直停在第一次的值）。
//!
//! 不关心取消的定时器统一走 [`forever`] / [`once`]。

use std::sync::Mutex;

use gtk::glib;

/// 活到进程结束的 source 都挂在这里（drop 即取消，所以要留着）。
static KEEP: Mutex<Vec<glib::SourceId>> = Mutex::new(Vec::new());

fn keep(id: glib::SourceId) {
    if let Ok(mut keep) = KEEP.lock() {
        keep.push(id);
    }
}

/// 周期性定时器，活到进程结束。
pub fn forever<F>(interval: std::time::Duration, f: F)
where
    F: FnMut() -> glib::ControlFlow + 'static,
{
    keep(glib::timeout_add_local(interval, f));
}

/// 一次性延迟任务，活到触发为止。
pub fn once(interval: std::time::Duration, f: impl FnOnce() + 'static) {
    keep(glib::timeout_add_local_once(interval, f));
}
