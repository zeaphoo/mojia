//! 历史库（`rusqlite`）：连接与执行都在 UI 侧，SQL/行类型来自 `mojia-web-core::history`。
//!
//! 为什么在 UI 侧：core 是"零 C 依赖"的纯逻辑层（docs/21 §6）；这里只做"把语句跑起来"。
//! 事件循环里都是本地小查询（有 `last_visit DESC` 索引），W2 先同步跑在主线程，
//! 数据量大到卡的时候再挪到后台线程（接口不变）。

use std::path::Path;

use mojia_web_core::history::{self as hcore, HistoryRow};
use rusqlite::{params, Connection};

pub struct HistoryDb {
    conn: Connection,
}

impl HistoryDb {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| format!("建目录失败：{err}"))?;
        }
        let conn = Connection::open(path).map_err(|err| format!("打开历史库失败：{err}"))?;
        // WAL：读写不互相堵，崩了也只丢最后几条
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        for statement in hcore::SCHEMA {
            conn.execute(statement, [])
                .map_err(|err| format!("建表失败：{err}"))?;
        }
        Ok(Self { conn })
    }

    /// 记录一次访问。同 URL 5 秒内不重复累加（连续点击/跳转不刷屏）
    pub fn record(&self, url: &str, title: &str, now: i64) -> Result<(), String> {
        if url.trim().is_empty() || url.starts_with("mojia://") {
            return Ok(());
        }
        let last: Option<i64> = self
            .conn
            .query_row(
                "SELECT last_visit FROM urls WHERE url = ?1",
                params![url],
                |row| row.get(0),
            )
            .ok();
        if let Some(last) = last {
            if now - last < 5 {
                return Ok(());
            }
        }
        self.conn
            .execute(hcore::UPSERT_URL, params![url, title, now])
            .map_err(|err| format!("写历史失败：{err}"))?;
        self.conn
            .execute(hcore::INSERT_VISIT, params![url, now])
            .map_err(|err| format!("写访问失败：{err}"))?;
        Ok(())
    }

    pub fn recent(&self, limit: usize) -> Vec<HistoryRow> {
        self.collect(hcore::RECENT, params![limit as i64])
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<HistoryRow> {
        let query = query.trim();
        if query.is_empty() {
            return self.recent(limit);
        }
        self.collect(hcore::SEARCH, params![hcore::like_pattern(query), limit as i64])
    }

    fn collect(&self, sql: &str, params: impl rusqlite::Params) -> Vec<HistoryRow> {
        let Ok(mut statement) = self.conn.prepare(sql) else {
            return Vec::new();
        };
        let rows = statement.query_map(params, |row| {
            Ok(HistoryRow {
                url: row.get(0)?,
                title: row.get(1)?,
                visit_count: row.get(2)?,
                last_visit: row.get(3)?,
            })
        });
        match rows {
            Ok(rows) => rows.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn delete(&self, url: &str) -> Result<(), String> {
        self.conn
            .execute(hcore::DELETE_URL_BY_URL, params![url])
            .map(|_| ())
            .map_err(|err| format!("删除历史失败：{err}"))
    }

    pub fn clear(&self) -> Result<(), String> {
        self.conn
            .execute(hcore::CLEAR_ALL, [])
            .map(|_| ())
            .map_err(|err| format!("清空历史失败：{err}"))
    }

    /// 面板上"清空历史（N 条）"用
    pub fn len(&self) -> i64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM urls", [], |row| row.get(0))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> (PathBuf, HistoryDb) {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-history-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("history.sqlite");
        let db = HistoryDb::open(&path).unwrap();
        (dir, db)
    }

    use std::path::PathBuf;

    #[test]
    fn record_and_read_back() {
        let (dir, db) = temp_db("record");
        db.record("https://a.b/", "A", 1_000).unwrap();
        db.record("https://c.d/", "C", 2_000).unwrap();
        let rows = db.recent(10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].url, "https://c.d/");
        assert_eq!(rows[0].visit_count, 1);
        assert_eq!(db.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn repeat_visit_increments_but_five_seconds_merges() {
        let (dir, db) = temp_db("repeat");
        db.record("https://a.b/", "A", 1_000).unwrap();
        db.record("https://a.b/", "A", 1_002).unwrap(); // 5 秒内，合并
        db.record("https://a.b/", "A2", 1_010).unwrap(); // 新的一次
        let row = db.recent(1).remove(0);
        assert_eq!(row.visit_count, 2);
        assert_eq!(row.title, "A2");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn search_matches_title_and_url() {
        let (dir, db) = temp_db("search");
        db.record("https://rust-lang.org/", "Rust", 1).unwrap();
        db.record("https://doc.rust-lang.org/", "Docs", 2).unwrap();
        db.record("https://example.com/", "Example", 3).unwrap();
        assert_eq!(db.search("rust", 10).len(), 2);
        assert_eq!(db.search("Example", 10).len(), 1);
        assert!(db.search("zig", 10).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn delete_and_clear() {
        let (dir, db) = temp_db("delete");
        db.record("https://a.b/", "A", 1).unwrap();
        db.record("https://c.d/", "C", 2).unwrap();
        db.delete("https://a.b/").unwrap();
        assert_eq!(db.recent(10).len(), 1);
        db.clear().unwrap();
        assert_eq!(db.recent(10).len(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn internal_pages_are_not_recorded() {
        let (dir, db) = temp_db("internal");
        db.record("mojia://start", "起始页", 1).unwrap();
        assert_eq!(db.recent(10).len(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }
}
