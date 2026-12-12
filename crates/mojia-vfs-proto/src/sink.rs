//! 流式结果的统一出口。
//!
//! 枚举、传输、长操作都用同一个 trait，而不是"枚举返回 `Vec`、传输返回 `Future`、
//! 事件另走一条 channel"。理由是**调用方的代码形状应该只由"是不是流"决定**，
//! 而不由"这是哪种操作"决定（`docs/25` §3 C2/C4、§4.6）。
//!
//! ## 这个 trait 故意不认识任何执行器
//!
//! 它没有 `async`、没有 `Future`、没有 tokio 类型——实现者可以是"往 GLib 主循环投一条
//! 消息"、"往 channel 里 push"、"直接往 `Vec` 里塞"。`mojia-vfs` 的客户端会把实现
//! 换成"跨线程投递"，GTK 侧再自己转成主循环回调（`docs/25` §4.6）。
//!
//! `Send` 是因为实现通常活在 worker 的 I/O 线程或客户端的后台线程里。

use crate::attr::FileInfo;
use crate::error::Error;
use crate::event::Progress;

/// 流式结果的出口。四个方法都可能在任意线程被调用。
pub trait Sink: Send {
    /// 一批行（枚举/查询）。批量投递，单条不单独回调（`docs/20` §4.3 的 64/512）。
    fn rows(&mut self, rows: Vec<FileInfo>);
    /// 进度。长操作必须发。
    fn progress(&mut self, progress: Progress);
    /// 正常结束（`entries`/`bytes` 是这次的总计）。
    fn done(&mut self, summary: crate::event::Summary);
    /// 出错结束。**之前已经投递的 `rows` 依然有效**——部分成功是合法结果。
    fn fail(&mut self, error: Error);
}

/// 什么都不做的实现：测试、以及"我只要 `Result`，不要流"的调用方。
#[derive(Clone, Copy, Debug, Default)]
pub struct NullSink;

impl Sink for NullSink {
    fn rows(&mut self, _rows: Vec<FileInfo>) {}
    fn progress(&mut self, _progress: Progress) {}
    fn done(&mut self, _summary: crate::event::Summary) {}
    fn fail(&mut self, _error: Error) {}
}
