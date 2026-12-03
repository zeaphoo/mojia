//! Stub 引擎：假页面，但**事件时序是真的**（Started → Progress → Committed → Finished）。
//!
//! 用途（docs/21 §4.2）：
//!
//! 1. 没有 WebKit 的机器/CI 上跑外壳与 UI 回归；
//! 2. 排查"是引擎的锅还是我们 UI 的锅"；
//! 3. 截图/录屏演示（窗口标题带 `[stub]`，不会让人误以为在跑真站点）。
//!
//! 历史栈、前进后退这些**逻辑**放在纯结构 [`StubState`] 里，好单测；
//! GTK 控件只是它的投影。

use std::collections::HashMap;

use gtk::prelude::*;

use crate::{channel, Engine, EngineEvent, LoadState, Profile, TabId};

/// 纯逻辑部分：每个标签一个 URL 历史栈。有测试。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct StubState {
    history: Vec<String>,
    pos: usize,
}

impl StubState {
    pub(crate) fn current(&self) -> Option<&str> {
        self.history.get(self.pos).map(String::as_str)
    }

    /// 导航：截断前进栈后压入
    pub(crate) fn navigate(&mut self, uri: &str) {
        if self.history.is_empty() {
            self.history.push(uri.to_string());
            self.pos = 0;
            return;
        }
        self.history.truncate(self.pos + 1);
        self.history.push(uri.to_string());
        self.pos = self.history.len() - 1;
    }

    pub(crate) fn back(&mut self) -> Option<&str> {
        if self.pos == 0 {
            return None;
        }
        self.pos -= 1;
        self.current()
    }

    pub(crate) fn forward(&mut self) -> Option<&str> {
        if self.pos + 1 >= self.history.len() {
            return None;
        }
        self.pos += 1;
        self.current()
    }

    pub(crate) fn can_go_back(&self) -> bool {
        self.pos > 0
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        self.pos + 1 < self.history.len()
    }
}

struct StubTab {
    page: gtk::Box,
    label: gtk::Label,
    state: StubState,
    zoom: f64,
}

pub struct StubEngine {
    tabs: HashMap<TabId, StubTab>,
    next_id: TabId,
    tx: async_channel::Sender<EngineEvent>,
    rx: async_channel::Receiver<EngineEvent>,
    /// `--stub-title` 会替换假页面的标题（截图/测试断言用）
    stub_title: std::rc::Rc<std::cell::RefCell<Option<String>>>,
}

impl StubEngine {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tabs: HashMap::new(),
            next_id: 1,
            tx,
            rx,
            stub_title: Default::default(),
        }
    }

    fn emit(&self, event: EngineEvent) {
        // unbounded：满了说明 UI 卡死，这里不阻塞引擎
        let _ = self.tx.try_send(event);
    }

    /// 假装加载完成：Started → 0.35 → Committed → 0.8 → Finished
    fn simulate_load(&self, tab: TabId, uri: &str) {
        let current_uri = uri.to_string();
        self.emit(EngineEvent::LoadChanged {
            tab,
            state: LoadState::Started,
        });
        self.emit(EngineEvent::Progress { tab, fraction: 0.0 });
        let title = self
            .stub_title
            .borrow()
            .clone()
            .unwrap_or_else(|| format!("[stub] {current_uri}"));

        let tx = self.tx.clone();
        let uri_for_events = current_uri.clone();
        let title_for_events = title.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let _ = tx.try_send(EngineEvent::UriChanged {
                tab,
                uri: uri_for_events.clone(),
            });
            let _ = tx.try_send(EngineEvent::TitleChanged {
                tab,
                title: title_for_events.clone(),
            });
            let _ = tx.try_send(EngineEvent::Progress {
                tab,
                fraction: 0.35,
            });
            let _ = tx.try_send(EngineEvent::LoadChanged {
                tab,
                state: LoadState::Committed,
            });
        });

        let tx = self.tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
            let _ = tx.try_send(EngineEvent::Progress {
                tab,
                fraction: 0.8,
            });
            let _ = tx.try_send(EngineEvent::Progress {
                tab,
                fraction: 1.0,
            });
            let _ = tx.try_send(EngineEvent::LoadChanged {
                tab,
                state: LoadState::Finished,
            });
        });
    }
}

impl Default for StubEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine for StubEngine {
    fn backend(&self) -> &'static str {
        "stub"
    }

    fn new_tab(&mut self, _profile: &Profile) -> TabId {
        let id = self.next_id;
        self.next_id += 1;

        let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        page.add_css_class("stub-page");
        page.set_valign(gtk::Align::Center);
        page.set_halign(gtk::Align::Center);
        page.set_hexpand(true);
        page.set_vexpand(true);

        let label = gtk::Label::new(Some("空标签"));
        label.add_css_class("stub-title");
        label.set_wrap(true);
        let hint = gtk::Label::new(Some("stub 引擎：没有 WebKit，事件时序是模拟的"));
        hint.add_css_class("stub-hint");
        page.append(&label);
        page.append(&hint);

        self.tabs.insert(
            id,
            StubTab {
                page,
                label,
                state: StubState::default(),
                zoom: 1.0,
            },
        );
        id
    }

    fn close_tab(&mut self, tab: TabId) {
        self.tabs.remove(&tab);
    }

    fn navigate(&mut self, tab: TabId, uri: &str) {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return;
        };
        entry.state.navigate(uri);
        entry.label.set_text(&format!("{uri}\n\n（stub 引擎的假页面）"));
        self.simulate_load(tab, uri);
    }

    fn back(&mut self, tab: TabId) {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return;
        };
        if let Some(uri) = entry.state.back().map(str::to_string) {
            entry.label.set_text(&format!("{uri}\n\n（stub 引擎的假页面）"));
            self.simulate_load(tab, &uri);
        }
    }

    fn forward(&mut self, tab: TabId) {
        let Some(entry) = self.tabs.get_mut(&tab) else {
            return;
        };
        if let Some(uri) = entry.state.forward().map(str::to_string) {
            entry.label.set_text(&format!("{uri}\n\n（stub 引擎的假页面）"));
            self.simulate_load(tab, &uri);
        }
    }

    fn reload(&mut self, tab: TabId, _bypass_cache: bool) {
        if let Some(uri) = self.uri(tab) {
            self.simulate_load(tab, &uri);
        }
    }

    fn stop(&mut self, tab: TabId) {
        self.emit(EngineEvent::LoadChanged {
            tab,
            state: LoadState::Finished,
        });
    }

    fn can_go_back(&self, tab: TabId) -> bool {
        self.tabs
            .get(&tab)
            .map(|t| t.state.can_go_back())
            .unwrap_or(false)
    }

    fn can_go_forward(&self, tab: TabId) -> bool {
        self.tabs
            .get(&tab)
            .map(|t| t.state.can_go_forward())
            .unwrap_or(false)
    }

    fn uri(&self, tab: TabId) -> Option<String> {
        self.tabs
            .get(&tab)
            .and_then(|t| t.state.current().map(str::to_string))
    }

    fn title(&self, tab: TabId) -> Option<String> {
        self.tabs.get(&tab).map(|t| t.label.text().to_string())
    }

    fn zoom(&self, tab: TabId) -> Option<f64> {
        self.tabs.get(&tab).map(|t| t.zoom)
    }

    fn set_zoom(&mut self, tab: TabId, factor: f64) {
        if let Some(entry) = self.tabs.get_mut(&tab) {
            entry.zoom = factor;
        }
    }

    fn widget(&self, tab: TabId) -> Option<gtk::Widget> {
        self.tabs.get(&tab).map(|t| t.page.clone().upcast())
    }

    fn events(&self) -> async_channel::Receiver<EngineEvent> {
        self.rx.clone()
    }

    fn set_stub_title(&mut self, title: &str) {
        *self.stub_title.borrow_mut() = Some(title.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::StubState;

    #[test]
    fn navigate_appends_and_tracks_position() {
        let mut state = StubState::default();
        assert_eq!(state.current(), None);
        state.navigate("a");
        state.navigate("b");
        assert_eq!(state.current(), Some("b"));
        assert!(state.can_go_back());
        assert!(!state.can_go_forward());
    }

    #[test]
    fn back_and_forward_walk_the_stack() {
        let mut state = StubState::default();
        for uri in ["a", "b", "c"] {
            state.navigate(uri);
        }
        assert_eq!(state.back(), Some("b"));
        assert_eq!(state.back(), Some("a"));
        assert_eq!(state.back(), None);
        assert!(state.can_go_forward());
        assert_eq!(state.forward(), Some("b"));
        assert_eq!(state.forward(), Some("c"));
        assert_eq!(state.forward(), None);
    }

    #[test]
    fn navigating_after_back_truncates_forward_stack() {
        let mut state = StubState::default();
        for uri in ["a", "b", "c"] {
            state.navigate(uri);
        }
        state.back();
        state.back(); // 现在在 a，前进栈有 b、c
        state.navigate("d");
        assert_eq!(state.current(), Some("d"));
        assert!(!state.can_go_forward());
        assert_eq!(state.back(), Some("a"));
    }
}
