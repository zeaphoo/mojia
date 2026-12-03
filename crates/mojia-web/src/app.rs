//! 应用状态：窗口列表、会话持久化、单实例转发。
//!
//! 单实例走 GApplication 自带的 `HANDLES_COMMAND_LINE`：第二个 `mojia-web URL`
//! 不会新起一个进程，而是把命令行**转发给已运行的实例**（D-Bus），
//! 由 [`AppState::start`] 决定"开新标签还是开新窗口"。这条路径不需要我们自己写 D-Bus 服务。
//!
//! 会话：任何会改变"标签集合/标题/URL"的动作都会 `schedule_save()`（2 秒防抖），
//! 关窗/退出时立刻落盘。启动时若会话坏了，改名 `session.json.bad` 再开空白会话。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use mojia_web_core::cli::{EngineMode, RunOptions};
use mojia_web_core::paths::Paths;
use mojia_web_core::session::{SessionSnapshot, WindowSnapshot};
use mojia_web_core::session_store::{self, LoadError};

use crate::window::WebWindow;

pub struct AppState {
    pub paths: Paths,
    pub engine_mode: EngineMode,
    pub stub_title: Option<String>,
    windows: RefCell<Vec<Weak<WebWindow>>>,
    started: Cell<bool>,
    save_scheduled: Cell<bool>,
}

impl AppState {
    pub fn new(paths: Paths, engine_mode: EngineMode, stub_title: Option<String>) -> Rc<Self> {
        Rc::new(Self {
            paths,
            engine_mode,
            stub_title,
            windows: RefCell::new(Vec::new()),
            started: Cell::new(false),
            save_scheduled: Cell::new(false),
        })
    }

    /// 处理一次"启动/第二实例转发"的命令行
    pub fn start(self: &Rc<Self>, app: &gtk::Application, opts: &RunOptions) {
        let first = !self.started.replace(true);

        // 隐私窗口：**从不**恢复会话，也不参与会话保存
        if opts.private {
            self.open_window(app, None, opts.target.as_deref(), true);
            return;
        }

        if first {
            let restored = self.restore(app);
            if !restored {
                // 没有（可用的）会话：开一个窗口，命令行给的目标就是它唯一的标签
                self.open_window(app, None, opts.target.as_deref(), false);
                return;
            }
            if opts.new_window {
                self.open_window(app, None, None, false);
            } else if let Some(target) = &opts.target {
                self.open_in_last_window(app, Some(target));
            }
            return;
        }

        // 已有窗口：`--new-window` 新开；否则在最近的窗口里开标签（浏览器惯例）
        if opts.new_window {
            self.open_window(app, None, opts.target.as_deref(), false);
        } else {
            self.open_in_last_window(app, opts.target.as_deref());
        }
    }

    pub fn open_window(
        self: &Rc<Self>,
        app: &gtk::Application,
        restore: Option<&WindowSnapshot>,
        initial_target: Option<&str>,
        private: bool,
    ) -> Rc<WebWindow> {
        tracing::debug!(
            "开窗口：private={private} restore={} target={initial_target:?}",
            restore.map(|r| r.tabs.len()).unwrap_or(0)
        );
        let window = WebWindow::open(app, self.clone(), restore, initial_target, private);
        self.windows.borrow_mut().push(Rc::downgrade(&window));
        self.prune();
        self.schedule_save();
        window
    }

    /// 在最近用过且还活着的窗口里开标签；一个都没有就开窗口
    pub fn open_in_last_window(self: &Rc<Self>, app: &gtk::Application, target: Option<&str>) {
        match self.last_window() {
            Some(window) => {
                window.open_tab(target);
                window.window.present();
            }
            None => {
                self.open_window(app, None, target, false);
            }
        }
    }

    pub fn last_window(&self) -> Option<Rc<WebWindow>> {
        self.prune();
        self.windows
            .borrow()
            .iter()
            .rev()
            .find_map(|weak| weak.upgrade())
    }

    fn prune(&self) {
        self.windows
            .borrow_mut()
            .retain(|weak| weak.strong_count() > 0);
    }

    pub fn live_windows(&self) -> Vec<Rc<WebWindow>> {
        self.prune();
        self.windows
            .borrow()
            .iter()
            .filter_map(|weak| weak.upgrade())
            .collect()
    }

    // ------------------------------------------------------------ 会话

    pub fn snapshot(&self) -> SessionSnapshot {
        // 隐私窗口不进会话（关掉就该什么都不剩）
        let windows: Vec<Rc<WebWindow>> = self
            .live_windows()
            .into_iter()
            .filter(|window| !window.is_private())
            .collect();
        let active = windows.len().saturating_sub(1);
        SessionSnapshot {
            windows: windows.iter().map(|window| window.tabs_snapshot()).collect(),
            active,
        }
    }

    pub fn save_now(&self) {
        let snapshot = self.snapshot();
        if snapshot.windows.is_empty() {
            // 所有窗口都关了：不要用空会话覆盖上一份（下次启动应该还能恢复）
            return;
        }
        let path = self.paths.session_file();
        match session_store::save(&path, &snapshot) {
            Ok(()) => tracing::debug!(
                "会话已保存：{} 个窗口 / {} 个标签 → {}",
                snapshot.windows.len(),
                snapshot.tab_count(),
                path.display()
            ),
            Err(err) => tracing::warn!("会话保存失败（{}）：{err}", path.display()),
        }
    }

    /// 2 秒防抖：连续切标签/导航/改标题只写一次盘
    pub fn schedule_save(self: &Rc<Self>) {
        if self.save_scheduled.replace(true) {
            return;
        }
        let this = self.clone();
        glib::timeout_add_seconds_local_once(2, move || {
            this.save_scheduled.set(false);
            this.save_now();
        });
    }

    fn restore(self: &Rc<Self>, app: &gtk::Application) -> bool {
        let path = self.paths.session_file();
        match session_store::load(&path) {
            Ok(snapshot) => {
                if snapshot.windows.is_empty() {
                    return false;
                }
                let mut restored = Vec::new();
                for window_state in &snapshot.windows {
                    let window = self.open_window(app, Some(window_state), None, false);
                    restored.push(window);
                }
                // 让最后激活的那个窗口拿到焦点
                if let Some(window) = restored.get(snapshot.active).or_else(|| restored.last()) {
                    window.window.present();
                }
                tracing::info!(
                    "会话已恢复：{} 个窗口 / {} 个标签",
                    snapshot.windows.len(),
                    snapshot.tab_count()
                );
                true
            }
            Err(LoadError::Missing) => false,
            Err(err) => {
                tracing::warn!("会话没恢复：{err}");
                if let Some(path) = session_store::quarantine(&self.paths.session_file()) {
                    tracing::warn!("坏会话已改名：{}", path.display());
                }
                false
            }
        }
    }
}
