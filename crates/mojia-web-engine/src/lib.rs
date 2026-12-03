//! 引擎层：**唯一允许 `use webkit6` 的地方**（docs/21 §4.1 的依赖纪律）。
//!
//! 对外只有两件东西：
//!
//! - [`Engine`]：创建/驱动标签、拿回一个可嵌进 GTK4 容器的 `gtk::Widget`；
//! - [`EngineEvent`]：引擎 → 外壳的单向事件流（加载状态、标题、URL、进度、崩溃…）。
//!
//! 为什么有 trait：不是为了"将来换引擎"，而是为了 [`stub::StubEngine`] ——
//! 没有 WebKit / 没有显示器的环境（CI、截图回归、排查"是引擎还是 UI 的锅"）里也能跑外壳
//! （`mojia-web --engine stub`，窗口标题带 `[stub]`）。

mod stub;

#[cfg(feature = "webkit")]
mod webkit;

use std::path::PathBuf;

use async_channel::{Receiver, Sender};
use mojia_web_core::cli::EngineMode;
use mojia_web_core::paths::Paths;

pub type TabId = u64;

/// 内部页（`mojia://start` / `mojia://about`）：内容在 core，协议在引擎注册
pub use mojia_web_core::internal;

/// 一个标签"住在哪个身份里"：隐私窗口用 `ephemeral`（不落盘）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub ephemeral: bool,
}

impl Profile {
    pub fn new(name: &str, paths: &Paths, ephemeral: bool) -> Self {
        let (data_dir, cache_dir) = paths.profile_dirs(name);
        Self {
            name: name.to_string(),
            data_dir,
            cache_dir,
            ephemeral,
        }
    }

    pub fn default_profile(paths: &Paths) -> Self {
        Self::new("default", paths, false)
    }

    pub fn private(paths: &Paths) -> Self {
        Self::new("private", paths, true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadState {
    Started,
    Redirected,
    Committed,
    Finished,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    LoadChanged {
        tab: TabId,
        state: LoadState,
    },
    TitleChanged {
        tab: TabId,
        title: String,
    },
    UriChanged {
        tab: TabId,
        uri: String,
    },
    Progress {
        tab: TabId,
        fraction: f64,
    },
    LoadFailed {
        tab: TabId,
        uri: String,
        message: String,
    },
    /// 页面进程崩了（WebKit 的 `web-process-terminated`）
    Crashed {
        tab: TabId,
    },
    /// 页面要求开新窗口/新标签（`target=_blank`）；由外壳决定怎么开
    NewWindowRequested {
        from: TabId,
        uri: String,
    },
    /// 站点要一项权限（默认拒绝；外壳弹窗后用 `respond_permission` 回答）
    PermissionRequested {
        request_id: u64,
        tab: TabId,
        origin: String,
        kind: mojia_web_core::permissions::PermissionKind,
    },
    /// 证书有问题（`load-failed-with-tls-errors`）
    TlsError {
        tab: TabId,
        uri: String,
        host: String,
    },
    /// 页面里的链接指向外部协议（`mailto:` / `magnet:` 等），交给系统
    ExternalNavigation {
        tab: TabId,
        uri: String,
    },
    /// 页内查找的命中情况（`counted-matches` 给的总数）
    FindResult {
        tab: TabId,
        matches: u32,
    },
    /// 下载已开始但**还没定路径**（配置里 `downloads.ask = true`）：
    /// 外壳弹「另存为…」，用户选完调 `set_download_destination`，取消就 `cancel_download`
    DownloadNeedsDestination {
        url: String,
        suggested: String,
        default_dir: String,
    },
    /// 页面在放声音（用来抑制空闲锁屏）
    AudioPlaying {
        tab: TabId,
        playing: bool,
    },
    DownloadStarted {
        url: String,
        path: String,
    },
    DownloadProgress {
        url: String,
        fraction: f64,
    },
    DownloadFinished {
        url: String,
        path: String,
        ok: bool,
        message: String,
    },
    /// 用户取消了下载（"另存为"里点了取消 / 面板里点取消）：面板上不留记录
    DownloadCancelled {
        url: String,
    },
}

impl EngineEvent {
    /// 事件归属的标签（下载/会话级事件返回 0，UI 侧不按标签过滤它们）
    pub fn tab(&self) -> TabId {
        match self {
            Self::LoadChanged { tab, .. }
            | Self::TitleChanged { tab, .. }
            | Self::UriChanged { tab, .. }
            | Self::Progress { tab, .. }
            | Self::LoadFailed { tab, .. }
            | Self::Crashed { tab }
            | Self::PermissionRequested { tab, .. }
            | Self::TlsError { tab, .. }
            | Self::ExternalNavigation { tab, .. }
            | Self::FindResult { tab, .. }
            | Self::AudioPlaying { tab, .. }
            | Self::NewWindowRequested { from: tab, .. } => *tab,
            Self::DownloadStarted { .. }
            | Self::DownloadProgress { .. }
            | Self::DownloadFinished { .. }
            | Self::DownloadNeedsDestination { .. }
            | Self::DownloadCancelled { .. } => 0,
        }
    }
}

pub trait Engine {
    /// `"webkit6"` / `"stub"`：状态栏与日志里显示，避免"以为在跑真页面"
    fn backend(&self) -> &'static str;

    fn new_tab(&mut self, profile: &Profile) -> TabId;
    fn close_tab(&mut self, tab: TabId);

    fn navigate(&mut self, tab: TabId, uri: &str);
    fn back(&mut self, tab: TabId);
    fn forward(&mut self, tab: TabId);
    fn reload(&mut self, tab: TabId, bypass_cache: bool);
    fn stop(&mut self, tab: TabId);

    fn can_go_back(&self, tab: TabId) -> bool;
    fn can_go_forward(&self, tab: TabId) -> bool;
    fn uri(&self, tab: TabId) -> Option<String>;
    fn title(&self, tab: TabId) -> Option<String>;
    fn zoom(&self, tab: TabId) -> Option<f64>;
    fn set_zoom(&mut self, tab: TabId, factor: f64);

    /// 嵌进 GTK4 容器的那个控件（同一个 tab 每次返回同一个）
    fn widget(&self, tab: TabId) -> Option<gtk::Widget>;

    fn events(&self) -> Receiver<EngineEvent>;

    /// 回答一次权限请求（见 [`EngineEvent::PermissionRequested`]）
    fn respond_permission(&mut self, _request_id: u64, _allow: bool) {}

    /// 用户点了"仍然继续"：允许这台主机的证书，并重新加载该标签
    fn allow_tls_host(&mut self, _tab: TabId, _host: &str) {}

    /// 取消一个正在进行/排队的下载（按 URL 匹配）
    fn cancel_download(&mut self, _url: &str) {}

    /// 配置下载行为：是否每次询问保存位置、默认目录
    fn configure_downloads(&mut self, _ask: bool, _dir: &str) {}

    /// 用户选好了路径（回应 `DownloadNeedsDestination`）
    fn set_download_destination(&mut self, _url: &str, _path: &str) {}

    /// 打印（WebKit 自己弹打印对话框）
    fn print(&mut self, _tab: TabId, _parent: Option<&gtk::Window>) {}

    /// 休眠：把该标签的页面对象放掉（会话/cookie 保留），点回来用 `restore` 重建
    fn discard(&mut self, _tab: TabId) {}

    fn is_discarded(&self, _tab: TabId) -> bool {
        false
    }

    /// 重建被休眠的标签并加载 `uri`；返回是否成功
    fn restore(&mut self, _tab: TabId, _uri: &str) -> bool {
        false
    }

    /// 抓一张缩略图（标签悬停预览用）。回调在 GTK 主线程里执行。
    fn snapshot(&mut self, _tab: TabId, _callback: Box<dyn FnOnce(Option<gdk::Texture>)>) {}

    /// 页内查找：空字符串 = 结束查找；`forward` 决定"下一个/上一个"
    fn find(&mut self, _tab: TabId, _text: &str, _forward: bool) {}

    fn stop_find(&mut self, _tab: TabId) {}

    /// 打开/关闭 DevTools（WebKit 的 inspector 是独立窗口）
    fn toggle_devtools(&mut self, _tab: TabId) {}

    /// 只对 stub 有意义：`--stub-title` 换掉假页面标题（截图/测试断言用）
    fn set_stub_title(&mut self, _title: &str) {}
}

/// 建引擎。`EngineMode::WebKit` 在没编进 `webkit` feature 时给出人能读的错误。
pub fn create(mode: EngineMode) -> Result<Box<dyn Engine>, String> {
    match mode {
        EngineMode::Stub => Ok(Box::new(stub::StubEngine::new())),
        EngineMode::WebKit => {
            #[cfg(feature = "webkit")]
            {
                Ok(Box::new(webkit::WebKitEngine::new()))
            }
            #[cfg(not(feature = "webkit"))]
            {
                Err("这次构建没编进 webkit 引擎（用 --engine stub，或装 libwebkitgtk-6.0-dev 后重新构建）"
                    .to_string())
            }
        }
    }
}

/// 事件通道的样板：引擎只拿 `Sender`，外壳只拿 `Receiver`
pub(crate) fn channel() -> (Sender<EngineEvent>, Receiver<EngineEvent>) {
    async_channel::unbounded()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths::from_env(|key| (key == "MOJIA_WEB_HOME").then(|| "/s".to_string()))
    }

    #[test]
    fn default_profile_dirs() {
        let profile = Profile::default_profile(&paths());
        assert_eq!(profile.data_dir, PathBuf::from("/s/data/profiles/default"));
        assert_eq!(profile.cache_dir, PathBuf::from("/s/cache/profiles/default"));
        assert!(!profile.ephemeral);
    }

    #[test]
    fn private_profile_is_ephemeral() {
        let private = Profile::private(&paths());
        assert!(private.ephemeral);
        assert_eq!(private.data_dir, PathBuf::from("/s/data/profiles/private"));
    }

    #[test]
    fn stub_engine_needs_no_webkit_and_no_display() {
        let engine = create(EngineMode::Stub).unwrap();
        assert_eq!(engine.backend(), "stub");
    }

    #[test]
    fn event_tab_accessor() {
        assert_eq!(EngineEvent::Crashed { tab: 7 }.tab(), 7);
        assert_eq!(
            EngineEvent::NewWindowRequested { from: 3, uri: "x".into() }.tab(),
            3
        );
        assert_eq!(
            EngineEvent::DownloadFinished {
                url: "u".into(),
                path: "p".into(),
                ok: true,
                message: String::new()
            }
            .tab(),
            0
        );
    }
}
