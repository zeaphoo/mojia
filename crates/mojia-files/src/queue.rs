//! 传输队列：一次只跑一个写操作，带进度条与取消。
//!
//! 为什么排队：`docs/20` §6.1 的"一次只跑一个操作"。两个复制同时写同一个目录时，
//! 冲突处理、撤销日志、状态栏文案都会变得没法解释。
//!
//! 进度来自 `core::ops::transfer::TransferTask` 的事件流（工作线程发、主循环收），
//! 所以大目录复制时界面还能动、还能点取消。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_files_core::ops::transfer::{
    ConflictPolicy, TransferEvent, TransferMode, TransferReport, TransferToken,
};

/// 一个排队中的传输任务。
#[derive(Debug, Clone)]
pub struct Job {
    /// 源。
    pub sources: Vec<String>,
    /// 目标文件夹。
    pub destination: String,
    /// 复制还是移动。
    pub mode: TransferMode,
    /// 冲突策略（由对话框决定）。
    pub policy: ConflictPolicy,
}

/// 队列发出来给窗口的事件。
#[derive(Debug, Clone)]
pub enum QueueEvent {
    /// 进度（`total == 0` 时界面用脉冲模式）。
    Progress {
        /// 已完成字节。
        done: u64,
        /// 预计总量（目录常为 0）。
        total: u64,
        /// 当前条目名。
        name: String,
    },
    /// 一个任务结束。
    Finished {
        /// 结果。
        report: Box<TransferReport>,
        /// 这是复制还是移动（决定撤销日志怎么写）。
        mode: TransferMode,
    },
    /// 队列空了。
    Idle,
}

/// 队列事件回调（窗口在里面放自己的弱引用）。
type OnEvent = Rc<RefCell<Option<Box<dyn Fn(QueueEvent)>>>>;

/// 传输队列控件（含进度条与取消按钮）。
pub struct Queue {
    root: gtk::Box,
    bar: gtk::ProgressBar,
    label: gtk::Label,
    cancel: gtk::Button,
    pending: RefCell<VecDeque<Job>>,
    running: Cell<bool>,
    token: RefCell<Option<TransferToken>>,
    on_event: OnEvent,
}

impl Queue {
    /// 建队列控件（默认隐藏，有任务时出现）。
    pub fn new() -> Rc<Self> {
        let bar = gtk::ProgressBar::new();
        bar.set_hexpand(true);
        bar.set_valign(gtk::Align::Center);
        let label = gtk::Label::new(None);
        label.add_css_class("dim-label");
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_width_chars(28);
        let cancel = gtk::Button::with_label("取消");
        cancel.add_css_class("flat");

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("transfer-queue");
        root.set_margin_top(4);
        root.set_margin_bottom(4);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.append(&label);
        root.append(&bar);
        root.append(&cancel);
        root.set_visible(false);

        let queue = Rc::new(Self {
            root,
            bar,
            label,
            cancel,
            pending: RefCell::new(VecDeque::new()),
            running: Cell::new(false),
            token: RefCell::new(None),
            on_event: OnEvent::default(),
        });

        let weak = Rc::downgrade(&queue);
        queue.cancel.connect_clicked(move |_| {
            if let Some(queue) = weak.upgrade() {
                queue.cancel_current();
            }
        });
        queue
    }

    /// 控件本体。
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// 接上事件回调（窗口用它刷状态栏、写撤销日志、刷新列表）。
    pub fn connect(&self, on_event: impl Fn(QueueEvent) + 'static) {
        *self.on_event.borrow_mut() = Some(Box::new(on_event));
    }

    /// 当前是否有任务在跑或排队。
    pub fn is_busy(&self) -> bool {
        self.running.get() || !self.pending.borrow().is_empty()
    }

    /// 排队。
    pub fn push(self: &Rc<Self>, job: Job) {
        self.pending.borrow_mut().push_back(job);
        self.start_next();
    }

    /// 取消当前任务（排队的任务保留）。
    fn cancel_current(&self) {
        if let Some(token) = self.token.borrow().as_ref() {
            token.cancel();
        }
    }

    fn emit(&self, event: QueueEvent) {
        if let Some(callback) = self.on_event.borrow().as_ref() {
            callback(event);
        }
    }

    fn start_next(self: &Rc<Self>) {
        if self.running.get() {
            return;
        }
        let Some(job) = self.pending.borrow_mut().pop_front() else {
            self.root.set_visible(false);
            self.emit(QueueEvent::Idle);
            return;
        };
        self.running.set(true);
        self.root.set_visible(true);
        tracing::debug!(sources = job.sources.len(), policy = ?job.policy, "队列开始一个任务");
        self.bar.set_fraction(0.0);
        self.label.set_text(if job.mode == TransferMode::Move {
            "正在移动…"
        } else {
            "正在复制…"
        });

        let task = mojia_files_core::ops::transfer::TransferTask::start(
            job.sources,
            job.destination,
            job.mode,
            job.policy,
        );
        self.token.replace(Some(task.token()));

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Some(event) = task.recv().await {
                let Some(this) = weak.upgrade() else { return };
                match event {
                    TransferEvent::Progress(progress) => {
                        this.label.set_text(&progress.current);
                        if progress.bytes_total > 0 {
                            #[allow(clippy::cast_precision_loss)]
                            let fraction =
                                (progress.bytes_done as f64 / progress.bytes_total as f64).min(1.0);
                            this.bar.set_fraction(fraction);
                        } else {
                            this.bar.pulse();
                        }
                        this.emit(QueueEvent::Progress {
                            done: progress.bytes_done,
                            total: progress.bytes_total,
                            name: progress.current,
                        });
                    }
                    TransferEvent::Done(report) => {
                        this.token.replace(None);
                        this.running.set(false);
                        this.bar.set_fraction(1.0);
                        this.emit(QueueEvent::Finished {
                            report: report.clone(),
                            mode: job.mode,
                        });
                        this.start_next();
                        return;
                    }
                }
            }
            // 通道关闭但没收到 Done：当作结束，别把队列卡死。
            if let Some(this) = weak.upgrade() {
                this.token.replace(None);
                this.running.set(false);
                this.start_next();
            }
        });
    }
}
