//! 书签：扁平列表（`书签树` 留到有文件夹需求时再加，W2 先不做假层级）。
//!
//! 存储是 JSON（人可读、可同步），写入走 [`crate::atomic`]。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::atomic;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: u64,
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// Unix 秒；排序/显示用
    #[serde(default)]
    pub added: u64,
}

impl Bookmark {
    pub fn display_title(&self) -> String {
        if self.title.trim().is_empty() {
            self.url.clone()
        } else {
            self.title.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    #[serde(default)]
    pub items: Vec<Bookmark>,
    #[serde(default)]
    next_id: u64,
}

impl Bookmarks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 添加；同 URL 已在书签里时只更新标题（返回 `false` 表示"已存在"）
    pub fn add(&mut self, url: &str, title: &str, now: u64) -> bool {
        if let Some(existing) = self.items.iter_mut().find(|b| b.url == url) {
            if !title.trim().is_empty() {
                existing.title = title.to_string();
            }
            return false;
        }
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Bookmark {
            id,
            url: url.to_string(),
            title: title.to_string(),
            added: now,
        });
        true
    }

    pub fn contains(&self, url: &str) -> bool {
        self.items.iter().any(|b| b.url == url)
    }

    /// 地址栏 ☆：有就删（返回 `true` 表示删掉了），没有就加
    pub fn toggle(&mut self, url: &str, title: &str, now: u64) -> bool {
        if let Some(index) = self.items.iter().position(|b| b.url == url) {
            self.items.remove(index);
            true
        } else {
            self.add(url, title, now);
            false
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|b| b.id != id);
        self.items.len() != before
    }

    pub fn get(&self, id: u64) -> Option<&Bookmark> {
        self.items.iter().find(|b| b.id == id)
    }

    /// 面板里的搜索：标题或 URL 含关键词（大小写无关），新的在前
    pub fn search(&self, query: &str) -> Vec<&Bookmark> {
        let query = query.trim().to_lowercase();
        let mut hits: Vec<&Bookmark> = self
            .items
            .iter()
            .filter(|b| {
                query.is_empty()
                    || b.url.to_lowercase().contains(&query)
                    || b.title.to_lowercase().contains(&query)
            })
            .collect();
        hits.sort_by_key(|bookmark| std::cmp::Reverse(bookmark.added));
        hits
    }

    pub fn load(path: &Path) -> Result<Self, LoadError> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| LoadError::Parse(err.to_string())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(err) => Err(LoadError::Io(err)),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        atomic::write_atomic_str(path, &format!("{json}\n"))
    }
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Parse(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "读书签失败：{err}"),
            Self::Parse(err) => write!(f, "书签文件不是合法 JSON：{err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Bookmarks {
        let mut bookmarks = Bookmarks::new();
        assert!(bookmarks.add("https://a.b/", "A", 100));
        assert!(bookmarks.add("https://c.d/", "C", 200));
        bookmarks
    }

    #[test]
    fn add_dedupes_by_url() {
        let mut bookmarks = sample();
        assert!(!bookmarks.add("https://a.b/", "A2", 300));
        assert_eq!(bookmarks.len(), 2);
        assert_eq!(bookmarks.get(1).unwrap().title, "A2");
    }

    #[test]
    fn toggle_adds_then_removes() {
        let mut bookmarks = Bookmarks::new();
        assert!(!bookmarks.toggle("https://x.y/", "X", 1));
        assert!(bookmarks.contains("https://x.y/"));
        assert!(bookmarks.toggle("https://x.y/", "X", 1));
        assert!(!bookmarks.contains("https://x.y/"));
    }

    #[test]
    fn search_is_case_insensitive_and_newest_first() {
        let mut bookmarks = Bookmarks::new();
        bookmarks.add("https://rust-lang.org/", "Rust", 10);
        bookmarks.add("https://doc.rust-lang.org/", "Docs", 20);
        let hits = bookmarks.search("RUST");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, 2);
        assert_eq!(bookmarks.search("").len(), 2);
        assert!(bookmarks.search("zig").is_empty());
    }

    #[test]
    fn display_title_falls_back_to_url() {
        let mut bookmarks = Bookmarks::new();
        bookmarks.add("https://a.b/", "  ", 1);
        assert_eq!(bookmarks.items[0].display_title(), "https://a.b/");
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-bookmarks-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("bookmarks.json");
        let bookmarks = sample();
        bookmarks.save(&path).unwrap();
        assert_eq!(Bookmarks::load(&path).unwrap(), bookmarks);
        assert!(!dir.join("bookmarks.json.tmp").exists());

        std::fs::write(&path, "{oops").unwrap();
        assert!(matches!(Bookmarks::load(&path), Err(LoadError::Parse(_))));
        // 缺文件 = 空书签，不是错误
        std::fs::remove_file(&path).unwrap();
        assert!(Bookmarks::load(&path).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
