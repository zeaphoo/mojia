//! 进程内共享的运行期状态：配置、profile、键位表，以及「配置变了」的通知。
//!
//! 窗口和首选项面板都持有同一份 `Rc<AppState>`；改配置只需要
//! `state.update_config(..)` → 所有窗口订阅的回调被调用 → 各自重新应用外观。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gio::prelude::*;
use mojia_terminal_core::{
    config::{self, Config, LoadStatus},
    keymap::Keymap,
    profile::Profile,
};

pub type SharedState = Rc<AppState>;

type Listener = Box<dyn Fn()>;

pub struct AppState {
    pub config: RefCell<Config>,
    pub profile: RefCell<Profile>,
    pub keymap: RefCell<Keymap>,
    pub config_path: Option<PathBuf>,
    listeners: RefCell<Vec<Listener>>,
}

impl AppState {
    /// 读配置（不存在就写模板）、算 profile 与键位表
    pub fn load() -> (SharedState, Vec<String>) {
        let path = config::default_config_path();
        let mut warnings = Vec::new();

        let (config, status) = match path.as_deref() {
            Some(path) => config::load_or_init(path),
            None => (Config::default(), LoadStatus::Created),
        };
        match &status {
            LoadStatus::Loaded => {}
            LoadStatus::Created => {
                if let Some(path) = &path {
                    tracing::info!(path = %path.display(), "已写出默认配置");
                }
            }
            LoadStatus::Invalid(err) => {
                warnings.push(format!("配置文件解析失败（已保留原文件）：{err}"));
            }
        }

        let prefer_dark = system_prefers_dark();
        let (profile, profile_warnings) = config.to_profile(prefer_dark);
        let (keymap, keymap_warnings) = config.keymap();
        warnings.extend(profile_warnings);
        warnings.extend(keymap_warnings);

        let state = Rc::new(Self {
            config: RefCell::new(config),
            profile: RefCell::new(profile),
            keymap: RefCell::new(keymap),
            config_path: path,
            listeners: RefCell::new(Vec::new()),
        });
        (state, warnings)
    }

    /// 配置变化后重算 profile / 键位表，并通知所有窗口
    pub fn update_config(&self, config: Config) -> Vec<String> {
        let prefer_dark = system_prefers_dark();
        let (profile, warnings) = config.to_profile(prefer_dark);
        let (keymap, keymap_warnings) = config.keymap();
        *self.config.borrow_mut() = config;
        *self.profile.borrow_mut() = profile;
        *self.keymap.borrow_mut() = keymap;

        let mut all = warnings;
        all.extend(keymap_warnings);

        let listeners = self.listeners.borrow();
        for listener in listeners.iter() {
            listener();
        }
        all
    }

    /// 保存到磁盘（没有路径 = 没有 HOME，静默跳过）
    pub fn save(&self) -> std::io::Result<()> {
        match &self.config_path {
            Some(path) => config::save(path, &self.config.borrow()),
            None => Ok(()),
        }
    }

    /// 注册「配置变了」回调（窗口销毁后自然失效也没关系，回调里用 Weak）
    pub fn subscribe(&self, listener: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Box::new(listener));
    }

    pub fn profile(&self) -> Profile {
        self.profile.borrow().clone()
    }

    /// 颜色是否深色（决定窗口 CSS class）
    pub fn is_dark(&self) -> bool {
        self.profile.borrow().is_dark()
    }
}

/// 系统偏好深色？（GNOME 的 `color-scheme`）
///
/// 没有 gsettings（非 GNOME 桌面）时退回"深色"，这也是终端的传统默认。
pub fn system_prefers_dark() -> bool {
    let settings = gio::Settings::new("org.gnome.desktop.interface");
    match settings.string("color-scheme").as_str() {
        "prefer-light" => false,
        "default" | "" => false,
        _ => true, // prefer-dark 或未来的其它值
    }
}
