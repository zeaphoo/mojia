//! WebKitGTK 6.0 实现（`webkit6` crate，gtk-rs 官方绑定）。
//!
//! 这一层只做三件事：**建 view / 把信号翻成 [`EngineEvent`] / 转发调用**。
//! 没有策略（"新标签还是复用"在 core），没有 UI 布局（在 `mojia-web`），
//! 也没有 `unsafe`（绑定已经处理完了）。
//!
//! 踩过的坑（都写在这里，别踩第二次）：
//!
//! 1. `WebView` 的 `settings` / `network_session` 是**构造属性**，用 `builder()` 给；
//!    2.52 已经没有 `new_with_settings` 这种函数了。
//! 2. 一切调用必须在 GTK 主线程（GObject 不是线程安全的）—— 本类型不是 `Send`。
//! 3. 事件通道用 `try_send`：UI 真卡死时**宁可丢事件也不要阻塞渲染进程的回调**。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::gio;
use gtk::prelude::*;
use webkit6::prelude::*;

use crate::{channel, Engine, EngineEvent, LoadState, Profile, TabId};

pub struct WebKitEngine {
    settings: webkit6::Settings,
    tabs: HashMap<TabId, webkit6::WebView>,
    /// 每个标签的网络会话（TLS 例外要按会话放行）
    sessions: HashMap<TabId, webkit6::NetworkSession>,
    /// 待用户回答的权限请求（`respond_permission` 时取出来 allow/deny）
    permissions: Rc<RefCell<HashMap<u64, webkit6::PermissionRequest>>>,
    /// 已休眠的标签（页面对象已释放，只剩 id/会话）
    discarded: std::collections::HashSet<TabId>,
    /// 已经给 FindController 接过信号的标签（懒接线：在第一次 find 时才连，
    /// 早于页面加载就连的话拿到的不是后面真正在用的那个控制器）
    find_wired: std::collections::HashSet<TabId>,
    /// 权限请求的 id 自增（信号回调里也要用）
    permission_ids: Rc<Cell<u64>>,
    /// 证书有问题的主机 → 证书对象（"仍然继续"时要用）
    tls_certs: Rc<RefCell<HashMap<(TabId, String), gio::TlsCertificate>>>,
    /// 进行中的下载（取消要拿到对象）；session 的回调里也要用，所以共享
    downloads: Rc<RefCell<HashMap<String, webkit6::Download>>>,
    /// 下载前是否询问保存位置（来自 config.toml）
    ask_destination: Rc<Cell<bool>>,
    /// 默认下载目录
    download_dir: Rc<RefCell<std::path::PathBuf>>,
    /// 用户主动取消的下载（`failed` 回调里要区分"取消"和"真失败"）
    cancelled: Rc<RefCell<std::collections::HashSet<String>>>,
    next_id: TabId,
    tx: async_channel::Sender<EngineEvent>,
    rx: async_channel::Receiver<EngineEvent>,
}

impl WebKitEngine {
    pub fn new() -> Self {
        let settings = webkit6::Settings::builder().build();
        // DevTools 面板（W6 做 UI，先别关掉能力）
        settings.set_enable_developer_extras(true);
        // `window.open()` 不自动开窗：一律交给外壳决定（§4.4 的 core 决策）
        settings.set_javascript_can_open_windows_automatically(false);

        let (tx, rx) = channel();

        // `mojia://` 内部页：注册在默认 WebContext 上（NetworkSession 共用它）
        if let Some(context) = webkit6::WebContext::default() {
            context.register_uri_scheme(mojia_web_core::internal::SCHEME, |request| {
                let uri = request.uri().map(|uri| uri.to_string()).unwrap_or_default();
                match mojia_web_core::internal::page(&uri) {
                    Some(page) => {
                        let bytes = glib::Bytes::from(page.body.as_bytes());
                        let stream = gio::MemoryInputStream::from_bytes(&bytes);
                        request.finish(&stream, bytes.len() as i64, Some(page.mime));
                    }
                    None => {
                        let mut error = glib::Error::new(
                            gio::IOErrorEnum::NotFound,
                            &format!("没有这个内部页：{uri}"),
                        );
                        request.finish_error(&mut error);
                    }
                }
            });
        } else {
            tracing::warn!("拿不到默认 WebContext，mojia:// 内部页不可用");
        }

        Self {
            settings,
            tabs: HashMap::new(),
            sessions: HashMap::new(),
            permissions: Rc::new(RefCell::new(HashMap::new())),
            permission_ids: Rc::new(Cell::new(1)),
            discarded: std::collections::HashSet::new(),
            find_wired: std::collections::HashSet::new(),
            tls_certs: Rc::new(RefCell::new(HashMap::new())),
            downloads: Rc::new(RefCell::new(HashMap::new())),
            ask_destination: Rc::new(Cell::new(false)),
            cancelled: Rc::new(RefCell::new(std::collections::HashSet::new())),
            download_dir: Rc::new(RefCell::new(
                mojia_web_core::paths::home_dir()
                    .map(|home| home.join("Downloads"))
                    .unwrap_or_else(|| std::path::PathBuf::from("/tmp")),
            )),
            next_id: 1,
            tx,
            rx,
        }
    }

    fn make_session(&mut self, profile: &Profile) -> webkit6::NetworkSession {
        let session = if profile.ephemeral {
            webkit6::NetworkSession::new_ephemeral()
        } else {
            let _ = std::fs::create_dir_all(&profile.data_dir);
            let _ = std::fs::create_dir_all(&profile.cache_dir);
            webkit6::NetworkSession::new(
                Some(&profile.data_dir.to_string_lossy()),
                Some(&profile.cache_dir.to_string_lossy()),
            )
        };
        let tx = self.tx.clone();
        let downloads = self.downloads.clone();
        let ask = self.ask_destination.clone();
        let dir = self.download_dir.clone();
        let cancelled = self.cancelled.clone();
        session.connect_download_started(move |_, download| {
            watch_download(&tx, &downloads, &ask, &dir, &cancelled, download);
        });
        session
    }

    /// 建一个 `WebView` 并把所有信号接上（`new_tab` 与"休眠后恢复"共用）
    fn create_view(
        &mut self,
        id: TabId,
        session: &webkit6::NetworkSession,
    ) -> Option<webkit6::WebView> {
        let view = webkit6::WebView::builder()
            .settings(&self.settings)
            .network_session(session)
            .build();
        // 坑：WebView 默认不 expand。塞进 GtkBox 后会被分配 0 高度 —— DOM 正常、事件正常、
        // 但窗口里**一片空白**（本机踩了半小时）。引擎层自己保证"我占满父容器"。
        view.set_hexpand(true);
        view.set_vexpand(true);

        let tx = self.tx.clone();
        view.connect_load_changed(move |_, event| {
            let state = match event {
                webkit6::LoadEvent::Started => LoadState::Started,
                webkit6::LoadEvent::Redirected => LoadState::Redirected,
                webkit6::LoadEvent::Committed => LoadState::Committed,
                webkit6::LoadEvent::Finished => LoadState::Finished,
                _ => return,
            };
            let _ = tx.try_send(EngineEvent::LoadChanged { tab: id, state });
        });

        let tx = self.tx.clone();
        view.connect_title_notify(move |view| {
            let title = view.title().map(|t| t.to_string()).unwrap_or_default();
            let _ = tx.try_send(EngineEvent::TitleChanged { tab: id, title });
        });

        let tx = self.tx.clone();
        view.connect_uri_notify(move |view| {
            if let Some(uri) = view.uri() {
                let _ = tx.try_send(EngineEvent::UriChanged {
                    tab: id,
                    uri: uri.to_string(),
                });
            }
        });

        let tx = self.tx.clone();
        view.connect_estimated_load_progress_notify(move |view| {
            let _ = tx.try_send(EngineEvent::Progress {
                tab: id,
                fraction: view.estimated_load_progress(),
            });
        });

        let tx = self.tx.clone();
        view.connect_load_failed(move |_, _event, uri, error| {
            // 返回 false = 让 WebKit 走它自己的错误页
            let _ = tx.try_send(EngineEvent::LoadFailed {
                tab: id,
                uri: uri.to_string(),
                message: error.message().to_string(),
            });
            false
        });

        let tx = self.tx.clone();
        view.connect_web_process_terminated(move |_, _reason| {
            let _ = tx.try_send(EngineEvent::Crashed { tab: id });
        });

        // `target=_blank` / `window.open()`：拿到目标 URL 后由外壳决定开在哪
        let tx = self.tx.clone();
        view.connect_create(move |_, action| {
            if let Some(uri) = action
                .request()
                .and_then(|request| request.uri())
                .map(|uri| uri.to_string())
            {
                let _ = tx.try_send(EngineEvent::NewWindowRequested { from: id, uri });
            }
            None
        });

        // ── 权限：默认拒绝，先问外壳（异步回答）────────────────────────
        let tx = self.tx.clone();
        let permissions = self.permissions.clone();
        let ids = self.permission_ids.clone();
        view.connect_permission_request(move |view, request| {
            let origin = view
                .uri()
                .and_then(|uri| mojia_web_core::permissions::origin_of(&uri))
                .unwrap_or_default();
            let kind = permission_kind(request);
            let request_id = ids.get();
            ids.set(request_id + 1);
            permissions.borrow_mut().insert(request_id, request.clone());
            let _ = tx.try_send(EngineEvent::PermissionRequested {
                request_id,
                tab: id,
                origin,
                kind,
            });
            true // 已接管：等用户点完再 allow/deny
        });

        // ── 页面里的外部协议链接：不在页面内打开，交给系统 ──────────────
        let tx = self.tx.clone();
        view.connect_decide_policy(move |_, decision, decision_type| {
            // 响应阶段：不是网页的东西（.bin/.zip/.pdf…）直接走下载
            if decision_type == webkit6::PolicyDecisionType::Response {
                let Some(response_decision) =
                    decision.downcast_ref::<webkit6::ResponsePolicyDecision>()
                else {
                    return false;
                };
                let Some(response) = response_decision.response() else {
                    return false;
                };
                let mime = response
                    .mime_type()
                    .map(|mime| mime.to_string())
                    .unwrap_or_default();
                tracing::debug!("响应策略：mime={mime:?} → download={}", wants_download(&mime));
                if wants_download(&mime) {
                    decision.download();
                    return true;
                }
                return false;
            }
            if decision_type != webkit6::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(navigation) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>()
            else {
                return false;
            };
            let Some(uri) = navigation
                .navigation_action()
                .and_then(|action| action.request())
                .and_then(|request| request.uri())
                .map(|uri| uri.to_string())
            else {
                return false;
            };
            if handles_scheme(&uri) {
                return false;
            }
            decision.ignore();
            let _ = tx.try_send(EngineEvent::ExternalNavigation { tab: id, uri });
            true
        });

        // ── 音频播放状态：用来抑制空闲锁屏 ──────────────────────────────
        let tx = self.tx.clone();
        view.connect_is_playing_audio_notify(move |view| {
            let _ = tx.try_send(EngineEvent::AudioPlaying {
                tab: id,
                playing: view.is_playing_audio(),
            });
        });

        // ── 证书有问题：记下证书（"仍然继续"要用），先不加载 ────────────
        let tx = self.tx.clone();
        let tls_certs = self.tls_certs.clone();
        view.connect_load_failed_with_tls_errors(move |_, uri, certificate, _flags| {
            let host = mojia_web_core::history::host_of(uri);
            tls_certs
                .borrow_mut()
                .insert((id, host.clone()), certificate.clone());
            let _ = tx.try_send(EngineEvent::TlsError {
                tab: id,
                uri: uri.to_string(),
                host,
            });
            true
        });

        Some(view)
    }
}

/// 下载：文件名去重、进度、结束/失败都翻成事件（下载面板就吃这三条）
fn watch_download(
    tx: &async_channel::Sender<EngineEvent>,
    downloads: &Rc<RefCell<HashMap<String, webkit6::Download>>>,
    ask_destination: &Rc<Cell<bool>>,
    download_dir: &Rc<RefCell<std::path::PathBuf>>,
    cancelled: &Rc<RefCell<std::collections::HashSet<String>>>,
    download: &webkit6::Download,
) {
    let dir = download_dir.borrow().clone();
    let _ = std::fs::create_dir_all(&dir);

        let url = download
            .request()
            .and_then(|request| request.uri())
            .map(|uri| uri.to_string())
            .unwrap_or_else(|| "about:blank".to_string());

        tracing::debug!("开始下载：{url} → {}", dir.display());
        // 记住对象，供"取消下载"用
        downloads.borrow_mut().insert(url.clone(), download.clone());

        let tx_for_dest = tx.clone();
        let url_for_dest = url.clone();
        let dir_for_dest = dir.clone();
        let ask = ask_destination.clone();
        download.connect_decide_destination(move |download, suggested| {
            if ask.get() {
                // 返回 true 但先不设路径：WebKit 会等我们（文档保证可以异步设）
                let _ = tx_for_dest.try_send(EngineEvent::DownloadNeedsDestination {
                    url: url_for_dest.clone(),
                    suggested: suggested.to_string(),
                    default_dir: dir_for_dest.to_string_lossy().to_string(),
                });
                return true;
            }
            let path = unique_path(&dir_for_dest, suggested);
            download.set_destination(&path.to_string_lossy());
            let _ = tx_for_dest.try_send(EngineEvent::DownloadStarted {
                url: url_for_dest.clone(),
                path: path.to_string_lossy().to_string(),
            });
            true
        });

        let tx_for_progress = tx.clone();
        let url_for_progress = url.clone();
        download.connect_estimated_progress_notify(move |download| {
            let _ = tx_for_progress.try_send(EngineEvent::DownloadProgress {
                url: url_for_progress.clone(),
                fraction: download.estimated_progress(),
            });
        });

        let tx_for_finish = tx.clone();
        let downloads_for_finish = downloads.clone();
        let url_for_finish = url.clone();
        download.connect_finished(move |download| {
            downloads_for_finish.borrow_mut().remove(&url_for_finish);
            // 没有目的地 = 被取消/没真正落盘，不要记成"已完成"
            if download.destination().is_none() {
                let _ = tx_for_finish.try_send(EngineEvent::DownloadCancelled {
                    url: url_for_finish.clone(),
                });
                return;
            }
            let _ = tx_for_finish.try_send(EngineEvent::DownloadFinished {
                url: url_for_finish.clone(),
                path: download
                    .destination()
                    .map(|path| path.to_string())
                    .unwrap_or_default(),
                ok: true,
                message: String::new(),
            });
        });

        let tx_for_failed = tx.clone();
        let downloads_for_failed = downloads.clone();
        let cancelled_for_failed = cancelled.clone();
        let url_for_failed = url.clone();
        download.connect_failed(move |download, error| {
            downloads_for_failed.borrow_mut().remove(&url_for_failed);
            if cancelled_for_failed.borrow_mut().remove(&url_for_failed) {
                let _ = tx_for_failed.try_send(EngineEvent::DownloadCancelled {
                    url: url_for_failed.clone(),
                });
                return;
            }
            let _ = tx_for_failed.try_send(EngineEvent::DownloadFinished {
                url: url.clone(),
                path: download
                    .destination()
                    .map(|path| path.to_string())
                    .unwrap_or_default(),
                ok: false,
                message: error.message().to_string(),
            });
        });
}

impl Default for WebKitEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine for WebKitEngine {
    fn backend(&self) -> &'static str {
        "webkit6"
    }

    fn new_tab(&mut self, profile: &Profile) -> TabId {
        let id = self.next_id;
        self.next_id += 1;

        let session = self.make_session(profile);
        self.sessions.insert(id, session.clone());
        if let Some(view) = self.create_view(id, &session) {
            self.tabs.insert(id, view);
        }
        id
    }

    fn close_tab(&mut self, tab: TabId) {
        self.tabs.remove(&tab);
        self.sessions.remove(&tab);
        self.discarded.remove(&tab);
        self.find_wired.remove(&tab);
    }

    fn discard(&mut self, tab: TabId) {
        if self.tabs.remove(&tab).is_some() {
            self.discarded.insert(tab);
        }
    }

    fn is_discarded(&self, tab: TabId) -> bool {
        self.discarded.contains(&tab)
    }

    fn restore(&mut self, tab: TabId, uri: &str) -> bool {
        if !self.discarded.contains(&tab) {
            return self.tabs.contains_key(&tab);
        }
        let Some(session) = self.sessions.get(&tab).cloned() else {
            return false;
        };
        let Some(view) = self.create_view(tab, &session) else {
            return false;
        };
        tracing::debug!("恢复休眠标签 tab={tab} uri={uri}");
        view.load_uri(uri);
        self.tabs.insert(tab, view);
        self.discarded.remove(&tab);
        true
    }

    fn snapshot(&mut self, tab: TabId, callback: Box<dyn FnOnce(Option<gdk::Texture>)>) {
        let Some(view) = self.tabs.get(&tab) else {
            callback(None);
            return;
        };
        // 用 FullDocument：后台标签的 `Visible` 快照会失败（它不在可视区域里）。
        // 之后在 `to_memory_texture` 里裁顶部一块、缩成缩略图比例。
        view.snapshot(
            webkit6::SnapshotRegion::FullDocument,
            webkit6::SnapshotOptions::NONE,
            None::<&gio::Cancellable>,
            move |result| match result {
                Ok(texture) => callback(Some(to_memory_texture(&texture))),
                Err(err) => {
                    tracing::debug!("snapshot 失败：{err}");
                    callback(None)
                }
            },
        );
    }

    fn navigate(&mut self, tab: TabId, uri: &str) {
        if let Some(view) = self.tabs.get(&tab) {
            view.load_uri(uri);
        }
    }

    fn back(&mut self, tab: TabId) {
        if let Some(view) = self.tabs.get(&tab) {
            view.go_back();
        }
    }

    fn forward(&mut self, tab: TabId) {
        if let Some(view) = self.tabs.get(&tab) {
            view.go_forward();
        }
    }

    fn reload(&mut self, tab: TabId, bypass_cache: bool) {
        if let Some(view) = self.tabs.get(&tab) {
            if bypass_cache {
                view.reload_bypass_cache();
            } else {
                view.reload();
            }
        }
    }

    fn stop(&mut self, tab: TabId) {
        if let Some(view) = self.tabs.get(&tab) {
            view.stop_loading();
        }
    }

    fn can_go_back(&self, tab: TabId) -> bool {
        self.tabs.get(&tab).map(|v| v.can_go_back()).unwrap_or(false)
    }

    fn can_go_forward(&self, tab: TabId) -> bool {
        self.tabs
            .get(&tab)
            .map(|v| v.can_go_forward())
            .unwrap_or(false)
    }

    fn uri(&self, tab: TabId) -> Option<String> {
        self.tabs
            .get(&tab)
            .and_then(|v| v.uri().map(|uri| uri.to_string()))
    }

    fn title(&self, tab: TabId) -> Option<String> {
        self.tabs
            .get(&tab)
            .and_then(|v| v.title().map(|title| title.to_string()))
    }

    fn zoom(&self, tab: TabId) -> Option<f64> {
        self.tabs.get(&tab).map(|v| v.zoom_level())
    }

    fn set_zoom(&mut self, tab: TabId, factor: f64) {
        if let Some(view) = self.tabs.get(&tab) {
            view.set_zoom_level(factor);
        }
    }

    fn widget(&self, tab: TabId) -> Option<gtk::Widget> {
        self.tabs.get(&tab).map(|v| v.clone().upcast::<gtk::Widget>())
    }

    fn events(&self) -> async_channel::Receiver<EngineEvent> {
        self.rx.clone()
    }

    fn find(&mut self, tab: TabId, text: &str, forward: bool) {
        let Some(view) = self.tabs.get(&tab) else {
            tracing::debug!("find: 没有标签 {tab}");
            return;
        };
        let Some(controller) = view.find_controller() else {
            tracing::debug!("find: 拿不到 FindController");
            return;
        };
        tracing::debug!("find: tab={tab} text={text:?} forward={forward}");
        if self.find_wired.insert(tab) {
            let tx = self.tx.clone();
            controller.connect_counted_matches(move |_controller, matches| {
                let _ = tx.try_send(EngineEvent::FindResult { tab, matches });
            });
            let tx = self.tx.clone();
            controller.connect_found_text(move |_controller, count| {
                let _ = tx.try_send(EngineEvent::FindResult { tab, matches: count });
            });
        }
        if text.is_empty() {
            controller.search_finish();
            return;
        }
        let options = webkit6::FindOptions::CASE_INSENSITIVE
            | webkit6::FindOptions::WRAP_AROUND
            | webkit6::FindOptions::AT_WORD_STARTS;
        // max_match_count：0 会让 WebKit 直接回 `G_MAXUINT`（-1，表示"没数"），
        // 给个上限它才会真的数（超过上限还是回 G_MAXUINT，我们在 UI 里显示成 "1000+"）
        const MAX_MATCHES: u32 = 1000;
        controller.search(text, options.bits(), MAX_MATCHES);
        if !forward {
            controller.search_previous();
        }
    }

    fn stop_find(&mut self, tab: TabId) {
        if let Some(controller) = self.tabs.get(&tab).and_then(|view| view.find_controller()) {
            controller.search_finish();
        }
    }

    fn toggle_devtools(&mut self, tab: TabId) {
        let Some(view) = self.tabs.get(&tab) else {
            tracing::debug!("devtools: 没有标签 {tab}");
            return;
        };
        let Some(inspector) = view.inspector() else {
            tracing::debug!("devtools: inspector() 返回 None");
            return;
        };

        if inspector.is_attached() {
            inspector.close();
        } else {
            // 独立窗口形式打开（不用 attach：那要自己做一块区域）
            inspector.show();
        }
    }

    fn respond_permission(&mut self, request_id: u64, allow: bool) {
        if let Some(request) = self.permissions.borrow_mut().remove(&request_id) {
            if allow {
                request.allow();
            } else {
                request.deny();
            }
        }
    }

    fn allow_tls_host(&mut self, tab: TabId, host: &str) {
        let Some(certificate) = self
            .tls_certs
            .borrow_mut()
            .remove(&(tab, host.to_string()))
        else {
            return;
        };
        if let Some(session) = self.sessions.get(&tab) {
            session.allow_tls_certificate_for_host(&certificate, host);
        }
        if let Some(view) = self.tabs.get(&tab) {
            view.reload();
        }
    }

    fn configure_downloads(&mut self, ask: bool, dir: &str) {
        self.ask_destination.set(ask);
        *self.download_dir.borrow_mut() = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&*self.download_dir.borrow());
    }

    fn set_download_destination(&mut self, url: &str, path: &str) {
        let Some(download) = self.downloads.borrow().get(url).cloned() else {
            return;
        };
        download.set_destination(path);
        let _ = self.tx.try_send(EngineEvent::DownloadStarted {
            url: url.to_string(),
            path: path.to_string(),
        });
    }

    fn print(&mut self, tab: TabId, parent: Option<&gtk::Window>) {
        let Some(view) = self.tabs.get(&tab) else { return };
        let operation = webkit6::PrintOperation::new(view);
        operation.run_dialog(parent);
    }

    fn cancel_download(&mut self, url: &str) {
        self.cancelled.borrow_mut().insert(url.to_string());
        if let Some(download) = self.downloads.borrow().get(url) {
            download.cancel();
        }
        let _ = self.tx.try_send(EngineEvent::DownloadCancelled {
            url: url.to_string(),
        });
    }
}

/// WebKit 的权限请求对象 → 我们的种类（认不出来的都算 `Other`）
fn permission_kind(request: &webkit6::PermissionRequest) -> mojia_web_core::permissions::PermissionKind {
    use mojia_web_core::permissions::PermissionKind as Kind;
    if request.is::<webkit6::GeolocationPermissionRequest>() {
        return Kind::Geolocation;
    }
    if request.is::<webkit6::NotificationPermissionRequest>() {
        return Kind::Notifications;
    }
    if let Some(media) = request.downcast_ref::<webkit6::UserMediaPermissionRequest>() {
        return if media.is_for_video_device() {
            Kind::Camera
        } else {
            Kind::Microphone
        };
    }
    if request.is::<webkit6::ClipboardPermissionRequest>() {
        return Kind::ClipboardRead;
    }
    if request.is::<webkit6::PointerLockPermissionRequest>() {
        return Kind::PointerLock;
    }
    Kind::Other
}

/// WebKit 给的是 GPU 纹理（dmabuf），在没有可用 GL 的机器上 `GtkPicture` 量不出尺寸、
/// 也画不出来。这里下载成内存纹理，并**缩小到缩略图尺寸**：`GtkPicture` 的自然尺寸
/// 就是纹理尺寸，不缩的话 popover 会被撑到整页那么大（踩过）。
const THUMB_MAX_WIDTH: usize = 320;
/// 缩略图按 16:9 裁顶部：后台标签只能用 FullDocument 抓（整页很高），裁一块才像"视口"
const THUMB_ASPECT: f64 = 16.0 / 9.0;

fn to_memory_texture(texture: &gdk::Texture) -> gdk::Texture {
    let src_w = texture.width().max(1) as usize;
    let src_h = texture.height().max(1) as usize;
    let mut src = vec![0u8; src_w * src_h * 4];
    texture.download(&mut src, src_w * 4);

    // 1) 裁顶部一块（16:9）
    let crop_h = (((src_w as f64) / THUMB_ASPECT) as usize).clamp(1, src_h);
    // 2) 最近邻缩到 320 宽
    let dst_w = src_w.min(THUMB_MAX_WIDTH);
    let dst_h = ((crop_h * dst_w) / src_w).max(1);
    let mut dst = vec![0u8; dst_w * dst_h * 4];
    for y in 0..dst_h {
        let sy = y * crop_h / dst_h;
        for x in 0..dst_w {
            let sx = x * src_w / dst_w;
            let src_i = (sy * src_w + sx) * 4;
            let dst_i = (y * dst_w + x) * 4;
            dst[dst_i..dst_i + 4].copy_from_slice(&src[src_i..src_i + 4]);
        }
    }
    let bytes = glib::Bytes::from(&dst);
    gdk::MemoryTexture::new(
        dst_w as i32,
        dst_h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        dst_w * 4,
    )
    .upcast()
}

/// 这个 MIME 类型该不该当下载处理（而不是当网页渲染）
///
/// WebKitGTK 默认会把 `application/octet-stream` 当作"能渲染的东西"去渲染，结果是白页；
/// 所以响应阶段必须自己判一次 `decision.download()`。
fn wants_download(mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() {
        // 没有 Content-Type：多半是服务器没配好，按下载处理（至少能拿到文件）
        return true;
    }
    // 这几大类都能直接渲染
    if mime.starts_with("text/")
        || mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
    {
        return false;
    }
    // application/* 里能渲染的只有少数几个
    const RENDERABLE: &[&str] = &[
        "application/xhtml+xml",
        "application/xml",
        "application/json",
        "application/javascript",
        "application/x-javascript",
        "application/manifest+json",
    ];
    if RENDERABLE.contains(&mime.as_str()) || mime.ends_with("+xml") {
        return false;
    }
    true
}

/// 我们自己能打开的协议（其它一律交给系统）
fn handles_scheme(uri: &str) -> bool {
    let scheme = uri
        .split_once(':')
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        scheme.as_str(),
        "http" | "https" | "file" | "about" | "mojia" | "view-source" | "data" | "blob"
    )
}

/// `report.pdf` 已存在就试 `report (1).pdf`、`report (2).pdf` …
fn unique_path(dir: &std::path::Path, suggested: &str) -> std::path::PathBuf {
    let name = std::path::Path::new(suggested)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "download".to_string());

    let stem = std::path::Path::new(&name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    let ext = std::path::Path::new(&name)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();

    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
        if n > 9999 {
            break;
        }
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::unique_path;

    use super::wants_download;

    #[test]
    fn downloads_for_non_renderable_types() {
        assert!(wants_download("application/octet-stream"));
        assert!(wants_download("application/zip"));
        assert!(wants_download("application/pdf"));
        assert!(wants_download("application/x-tar"));
        assert!(wants_download(""));
        assert!(wants_download("binary/octet-stream"));
    }

    #[test]
    fn renders_normal_pages_and_media() {
        assert!(!wants_download("text/html"));
        assert!(!wants_download("text/html; charset=utf-8"));
        assert!(!wants_download("text/plain"));
        assert!(!wants_download("image/png"));
        assert!(!wants_download("video/mp4"));
        assert!(!wants_download("audio/ogg"));
        assert!(!wants_download("application/xhtml+xml"));
        assert!(!wants_download("application/json"));
        assert!(!wants_download("image/svg+xml"));
    }

    #[test]
    fn unique_path_adds_suffix() {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-dl-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let first = unique_path(&dir, "a.txt");
        assert_eq!(first.file_name().unwrap(), "a.txt");
        std::fs::write(&first, b"x").unwrap();

        let second = unique_path(&dir, "a.txt");
        assert_eq!(second.file_name().unwrap(), "a (1).txt");
        std::fs::write(&second, b"x").unwrap();

        assert_eq!(unique_path(&dir, "a.txt").file_name().unwrap(), "a (2).txt");
        // 带路径的 suggested 只取文件名（防目录穿越）
        assert_eq!(
            unique_path(&dir, "../../etc/passwd").file_name().unwrap(),
            "passwd"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

