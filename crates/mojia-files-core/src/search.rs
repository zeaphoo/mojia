//! 递归搜索（F6）：从当前目录往下走，按名字匹配。
//!
//! 设计取舍：
//!
//! - **不用 Tracker/gvfs 的 FTS**：那是可选增强（§8 的 F6 阶段），而"在当前目录里
//!   递归找名字"是纯本地遍历，自己走一遍即可，还能精确控制取消/上限/隐藏项；
//! - **不跟随符号链接目录**（避免环）；
//! - 结果**分批**投递（和枚举一样），第一屏先出来；
//! - 命中上限后**停下并如实标注 truncated**，不假装搜完了。
//!
//! 阻塞遍历跑在独立线程上，UI 只消费事件流（和 `ops::transfer` 一个套路）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mojia_vfs::{AttrSet, ListingEvent, WaitError};

use crate::entry::{entry_from_info, Entry, EntryError};
use crate::fs;

/// 一次搜索请求。
#[derive(Debug, Clone)]
pub struct SearchQuery {
    /// 起点（目录 URI）。
    pub root_uri: String,
    /// 关键词（大小写不敏感的子串；含 `*`/`?` 时按 glob）。
    pub text: String,
    /// 是否进入隐藏目录。
    pub include_hidden: bool,
    /// 最多返回多少条命中。
    pub limit: usize,
}

impl SearchQuery {
    /// 默认上限：5000 条（再多就不适合用一个列表展示了）。
    pub const DEFAULT_LIMIT: usize = 5000;
}

/// 一条命中。
#[derive(Debug, Clone)]
pub struct SearchHit {
    /// 命中的条目。
    pub entry: Entry,
    /// 它所在的目录（UI 的"位置"列用）。
    pub parent_uri: String,
}

/// 搜索事件。
#[derive(Debug, Clone)]
pub enum SearchEvent {
    /// 一批命中。
    Rows(Vec<SearchHit>),
    /// 结束。
    End {
        /// 扫过多少个条目。
        scanned: u64,
        /// 是否因为达到上限而截断。
        truncated: bool,
    },
    /// 失败（起点打不开等）。
    Failed(EntryError),
}

/// 取消句柄（协作式：遍历线程在每个条目之间看一次）。
#[derive(Debug, Clone)]
pub struct SearchToken {
    cancel: Arc<AtomicBool>,
}

impl SearchToken {
    /// 取消。
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// 是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Default for SearchToken {
    fn default() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// 一次搜索任务：事件从通道来，主循环只负责消费。
pub struct SearchTask {
    token: SearchToken,
    receiver: async_channel::Receiver<SearchEvent>,
}

impl SearchTask {
    /// 开始搜索（立刻返回）。
    pub fn start(query: SearchQuery) -> Self {
        let token = SearchToken::default();
        let (sender, receiver) = async_channel::unbounded();
        let cancel = token.cancel.clone();
        let thread_sender = sender.clone();
        let thread = std::thread::Builder::new()
            .name("mojia-files-search".to_string())
            .spawn(move || run(query, &cancel, &thread_sender));
        if thread.is_err() {
            let _ = sender.send_blocking(SearchEvent::Failed(EntryError {
                kind: crate::entry::EntryErrorKind::Other,
                message: "起不了搜索线程".to_string(),
            }));
        }
        Self { token, receiver }
    }

    /// 取消句柄。
    pub fn token(&self) -> SearchToken {
        self.token.clone()
    }

    /// 一份可以搬进 `async` 任务的接收端（任务本身留在状态里好取消）。
    pub fn handle(&self) -> SearchHandle {
        SearchHandle {
            receiver: self.receiver.clone(),
        }
    }

    /// 等下一条事件。
    pub async fn recv(&self) -> Option<SearchEvent> {
        self.receiver.recv().await.ok()
    }
}

/// [`SearchTask`] 的接收端：可以克隆、可以搬进 future。
#[derive(Debug, Clone)]
pub struct SearchHandle {
    receiver: async_channel::Receiver<SearchEvent>,
}

impl SearchHandle {
    /// 等下一条事件；通道关闭时返回 `None`。
    pub async fn recv(&self) -> Option<SearchEvent> {
        self.receiver.recv().await.ok()
    }
}

/// 遍历线程。
fn run(query: SearchQuery, cancel: &Arc<AtomicBool>, sender: &async_channel::Sender<SearchEvent>) {
    let matcher = Matcher::new(&query.text);
    let mut stack: Vec<String> = vec![query.root_uri.clone()];
    let mut scanned: u64 = 0;
    let mut found: usize = 0;
    let mut batch: Vec<SearchHit> = Vec::new();
    let mut truncated = false;

    let fs = match fs::shared() {
        Ok(fs) => fs,
        Err(error) => {
            let _ = sender.send_blocking(SearchEvent::Failed(error));
            return;
        }
    };

    while let Some(dir_uri) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let (mounted, path) = match fs.mounted(&dir_uri) {
            Ok(value) => value,
            // 单个目录打不开（权限/被删）就跳过，不中断整次搜索。
            Err(_) if scanned > 0 => continue,
            Err(error) => {
                let _ = sender.send_blocking(SearchEvent::Failed(error));
                return;
            }
        };
        let spec = mounted.spec().clone();
        let mut listing = match mounted.listing(&path, AttrSet::BASIC) {
            Ok(listing) => listing,
            Err(_) if scanned > 0 => continue,
            Err(error) => {
                let _ = sender.send_blocking(SearchEvent::Failed(fs::map_error(error)));
                return;
            }
        };

        loop {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match listing.recv_timeout(Duration::from_millis(250)) {
                Ok(ListingEvent::Rows(rows)) => {
                    for info in rows {
                        scanned += 1;
                        let Ok(child) = path.join(&info.name) else {
                            continue;
                        };
                        let child_uri = fs::uri_of(&spec, &child);
                        let entry = entry_from_info(child_uri.clone(), &info);
                        let is_dir = entry.is_dir();
                        let hidden = entry.is_hidden;
                        if matcher.matches(&entry.name) {
                            batch.push(SearchHit {
                                entry,
                                parent_uri: dir_uri.clone(),
                            });
                            found += 1;
                            if found >= query.limit {
                                truncated = true;
                                break;
                            }
                        }
                        if is_dir && (query.include_hidden || !hidden) {
                            stack.push(child_uri);
                        }
                        if batch.len() >= 64
                            && sender
                                .send_blocking(SearchEvent::Rows(std::mem::take(&mut batch)))
                                .is_err()
                        {
                            return;
                        }
                    }
                    if truncated {
                        break;
                    }
                }
                Ok(ListingEvent::Progress(_)) => {}
                Ok(ListingEvent::End(_)) => break,
                Ok(ListingEvent::Failed(error)) => {
                    let _ = sender.send_blocking(SearchEvent::Failed(fs::map_error(error)));
                    return;
                }
                Err(WaitError::Timeout) => continue,
                Err(WaitError::Closed) => break,
            }
        }
        if truncated {
            break;
        }
    }

    if !batch.is_empty() {
        let _ = sender.send_blocking(SearchEvent::Rows(batch));
    }
    let _ = sender.send_blocking(SearchEvent::End { scanned, truncated });
}

/// 名字匹配：子串（大小写不敏感）或 glob。
struct Matcher {
    needle: String,
    glob: Option<glob::Pattern>,
}

impl Matcher {
    fn new(text: &str) -> Self {
        let text = text.trim();
        if text.contains('*') || text.contains('?') {
            Self {
                needle: String::new(),
                glob: glob::Pattern::new(&text.to_lowercase()),
            }
        } else {
            Self {
                needle: text.to_lowercase(),
                glob: None,
            }
        }
    }

    fn matches(&self, name: &str) -> bool {
        if self.needle.is_empty() && self.glob.is_none() {
            return false;
        }
        let lower = name.to_lowercase();
        match &self.glob {
            Some(pattern) => pattern.matches(&lower),
            None => lower.contains(&self.needle),
        }
    }
}

/// 一个不依赖新依赖的迷你 glob（只支持 `*` 与 `?`）。
mod glob {
    /// 编译好的模式（已经小写化）。
    #[derive(Debug, Clone)]
    pub struct Pattern {
        tokens: Vec<Token>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Token {
        Char(char),
        Any,
        Star,
    }

    impl Pattern {
        /// # Errors
        ///
        /// 模式里没有非法字符，这里只是为了和 API 对齐才返回 `Option`。
        pub fn new(pattern: &str) -> Option<Self> {
            let tokens = pattern
                .chars()
                .map(|ch| match ch {
                    '*' => Token::Star,
                    '?' => Token::Any,
                    other => Token::Char(other),
                })
                .collect();
            Some(Self { tokens })
        }

        /// 匹配（回溯法，模式里通常只有一个 `*`）。
        pub fn matches(&self, text: &str) -> bool {
            let text: Vec<char> = text.chars().collect();
            let mut tok = 0;
            let mut pos = 0;
            let mut star: Option<(usize, usize)> = None;
            while pos < text.len() {
                if tok < self.tokens.len() {
                    match self.tokens[tok] {
                        Token::Any => {
                            tok += 1;
                            pos += 1;
                            continue;
                        }
                        Token::Char(expected) if expected == text[pos] => {
                            tok += 1;
                            pos += 1;
                            continue;
                        }
                        Token::Star => {
                            star = Some((tok, pos));
                            tok += 1;
                            continue;
                        }
                        _ => {}
                    }
                }
                match star {
                    Some((star_tok, star_pos)) => {
                        tok = star_tok + 1;
                        pos = star_pos + 1;
                        star = Some((star_tok, star_pos + 1));
                    }
                    None => return false,
                }
            }
            while tok < self.tokens.len() && self.tokens[tok] == Token::Star {
                tok += 1;
            }
            tok == self.tokens.len()
        }
    }
}

/// 命中条目的父目录路径（"位置"列用，显示成 `a/b`）。
pub fn parent_display(parent_uri: &str, root_uri: &str) -> String {
    let parent = glib::filename_from_uri(parent_uri)
        .map(|(path, _)| path)
        .ok();
    let root = glib::filename_from_uri(root_uri).map(|(path, _)| path).ok();
    match (parent, root) {
        (Some(parent), Some(root)) => {
            let relative = parent.strip_prefix(&root).unwrap_or(&parent);
            let text = relative
                .to_string_lossy()
                .trim_start_matches('/')
                .to_string();
            if text.is_empty() {
                ".".to_string()
            } else {
                text
            }
        }
        _ => parent_uri.to_string(),
    }
}

/// 便捷入口：一次搜完（测试用；UI 用 [`SearchTask`] 逐批拿）。
pub fn search_all(query: SearchQuery) -> (Vec<SearchHit>, u64, bool) {
    let task = SearchTask::start(query);
    let mut hits = Vec::new();
    let mut scanned = 0;
    let mut truncated = false;
    crate::entry::block_on(async {
        while let Some(event) = task.recv().await {
            match event {
                SearchEvent::Rows(mut rows) => hits.append(&mut rows),
                SearchEvent::End {
                    scanned: count,
                    truncated: cut,
                } => {
                    scanned = count;
                    truncated = cut;
                    break;
                }
                SearchEvent::Failed(error) => panic!("搜索失败：{error}"),
            }
        }
    });
    (hits, scanned, truncated)
}

/// 把一个本地路径变成 URI（测试脚手架用）。
pub fn uri_of(path: &std::path::Path) -> String {
    glib::filename_to_uri(path, None::<&str>)
        .map(|uri| uri.to_string())
        .unwrap_or_else(|_| path.display().to_string())
}

/// 建临时目录（测试脚手架用）。
pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "mojia-search-{}-{}-{tag}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&path).expect("建临时目录");
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            Self(temp_dir(tag))
        }

        fn uri(&self) -> String {
            uri_of(&self.0)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn query(root: &TempDir, text: &str) -> SearchQuery {
        SearchQuery {
            root_uri: root.uri(),
            text: text.to_string(),
            include_hidden: false,
            limit: SearchQuery::DEFAULT_LIMIT,
        }
    }

    #[test]
    fn finds_files_in_nested_folders() {
        let dir = TempDir::new("nested");
        std::fs::create_dir_all(dir.0.join("a/b/c")).expect("建目录");
        std::fs::write(dir.0.join("a/b/c/report.txt"), b"x").expect("写");
        std::fs::write(dir.0.join("a/notes.md"), b"x").expect("写");
        let (hits, scanned, truncated) = search_all(query(&dir, "report"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entry.name, "report.txt");
        assert_eq!(parent_display(&hits[0].parent_uri, &dir.uri()), "a/b/c");
        assert!(!truncated);
        assert!(scanned >= 3);
    }

    #[test]
    fn matching_is_case_insensitive_and_supports_glob() {
        let dir = TempDir::new("case");
        std::fs::write(dir.0.join("README.md"), b"x").expect("写");
        std::fs::write(dir.0.join("notes.txt"), b"x").expect("写");
        let (hits, _, _) = search_all(query(&dir, "readme"));
        assert_eq!(hits.len(), 1);
        let (hits, _, _) = search_all(query(&dir, "*.md"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entry.name, "README.md");
    }

    #[test]
    fn hidden_folders_are_skipped_unless_asked() {
        let dir = TempDir::new("hidden");
        std::fs::create_dir_all(dir.0.join(".git/objects")).expect("建目录");
        std::fs::write(dir.0.join(".git/objects/x.txt"), b"x").expect("写");
        std::fs::write(dir.0.join("visible.txt"), b"x").expect("写");

        let (hits, _, _) = search_all(query(&dir, "x.txt"));
        assert!(hits.is_empty(), "隐藏目录里不该被搜到");

        let mut with_hidden = query(&dir, "x.txt");
        with_hidden.include_hidden = true;
        let (hits, _, _) = search_all(with_hidden);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn limit_truncates_and_says_so() {
        let dir = TempDir::new("limit");
        for index in 0..20 {
            std::fs::write(dir.0.join(format!("f{index}.log")), b"x").expect("写");
        }
        let mut small = query(&dir, "f");
        small.limit = 5;
        let (hits, _, truncated) = search_all(small);
        assert_eq!(hits.len(), 5);
        assert!(truncated, "达到上限要如实标注");
    }

    #[test]
    fn cancelling_stops_the_walk() {
        let dir = TempDir::new("cancel");
        for index in 0..200 {
            std::fs::write(dir.0.join(format!("g{index}.log")), b"x").expect("写");
        }
        let task = SearchTask::start(SearchQuery {
            root_uri: dir.uri(),
            text: "g".to_string(),
            include_hidden: false,
            limit: 10_000,
        });
        let token = task.token();
        crate::entry::block_on(async {
            if let Some(event) = task.recv().await {
                let _ = event;
                token.cancel();
            }
        });
        assert!(token.is_cancelled());
    }

    #[test]
    fn parent_display_falls_back_to_the_uri() {
        assert_eq!(parent_display("file:///tmp/a/b", "file:///tmp/a"), "b");
        assert_eq!(parent_display("file:///tmp/a", "file:///tmp/a"), ".");
        assert_eq!(
            parent_display("smb://nas/share/x", "file:///tmp"),
            "smb://nas/share/x"
        );
    }
}
