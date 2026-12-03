//! 下载列表：内存 + `downloads.json`（原子写）。只留最近 100 条。
//!
//! 真正的下载由 WebKit 做（`mojia-web-engine` 里接 `download-started`，
//! 自动落到 `~/Downloads` 并做重名去重），这里只维护"面板上要显示的那份状态"。

use std::path::Path;

use mojia_web_core::atomic;
use serde::{Deserialize, Serialize};

const KEEP: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DownloadItem {
    pub url: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub fraction: f64,
    pub state: DownloadState,
    #[serde(default)]
    pub message: String,
}

impl DownloadItem {
    pub fn file_name(&self) -> String {
        std::path::Path::new(&self.path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.url.clone())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Downloads {
    #[serde(default)]
    pub items: Vec<DownloadItem>,
}

impl Downloads {
    #[allow(dead_code)] // 测试与外部构造用；运行期从 `load()` 来
    pub fn new() -> Self {
        Self::default()
    }

    fn find(&mut self, url: &str) -> Option<&mut DownloadItem> {
        self.items.iter_mut().find(|item| item.url == url)
    }

    pub fn started(&mut self, url: &str, path: &str) {
        if let Some(item) = self.find(url) {
            item.path = path.to_string();
            item.fraction = 0.0;
            item.state = DownloadState::Running;
            item.message.clear();
            return;
        }
        self.items.insert(
            0,
            DownloadItem {
                url: url.to_string(),
                path: path.to_string(),
                fraction: 0.0,
                state: DownloadState::Running,
                message: String::new(),
            },
        );
        self.items.truncate(KEEP);
    }

    pub fn progress(&mut self, url: &str, fraction: f64) {
        if let Some(item) = self.find(url) {
            item.fraction = fraction.clamp(0.0, 1.0);
        }
    }

    pub fn finished(&mut self, url: &str, path: &str, ok: bool, message: &str) {
        if let Some(item) = self.find(url) {
            item.path = if path.is_empty() {
                item.path.clone()
            } else {
                path.to_string()
            };
            item.state = if ok {
                DownloadState::Done
            } else {
                DownloadState::Failed
            };
            item.fraction = if ok { 1.0 } else { item.fraction };
            item.message = message.to_string();
            return;
        }
        self.started(url, path);
        self.finished(url, path, ok, message);
    }

    /// 从列表里删掉一条（不影响磁盘上的文件）
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.url != url);
        self.items.len() != before
    }

    pub fn active(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.state == DownloadState::Running)
            .count()
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        atomic::write_atomic_str(path, &format!("{json}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn started_then_progress_then_finished() {
        let mut downloads = Downloads::new();
        downloads.started("https://a/b.pdf", "/d/b.pdf");
        assert_eq!(downloads.active(), 1);
        downloads.progress("https://a/b.pdf", 2.0); // 夹到 1.0
        assert_eq!(downloads.items[0].fraction, 1.0);
        downloads.finished("https://a/b.pdf", "/d/b.pdf", true, "");
        assert_eq!(downloads.items[0].state, DownloadState::Done);
        assert_eq!(downloads.active(), 0);
        assert_eq!(downloads.items[0].file_name(), "b.pdf");
    }

    #[test]
    fn failure_marks_state_and_message() {
        let mut downloads = Downloads::new();
        downloads.started("u", "/d/x");
        downloads.finished("u", "/d/x", false, "磁盘满了");
        assert_eq!(downloads.items[0].state, DownloadState::Failed);
        assert_eq!(downloads.items[0].message, "磁盘满了");
    }

    #[test]
    fn finished_without_started_creates_item() {
        let mut downloads = Downloads::new();
        downloads.finished("u", "/d/x", true, "");
        assert_eq!(downloads.items.len(), 1);
        assert_eq!(downloads.items[0].state, DownloadState::Done);
    }

    #[test]
    fn newest_first_and_capped() {
        let mut downloads = Downloads::new();
        for i in 0..150 {
            downloads.started(&format!("u{i}"), &format!("/d/{i}"));
        }
        assert!(downloads.items.len() <= 100);
        assert_eq!(downloads.items[0].url, "u149");
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-downloads-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("downloads.json");
        let mut downloads = Downloads::new();
        downloads.started("https://a/b.pdf", "/d/b.pdf");
        downloads.save(&path).unwrap();
        assert_eq!(Downloads::load(&path), downloads);
        std::fs::remove_dir_all(&dir).ok();
    }
}
