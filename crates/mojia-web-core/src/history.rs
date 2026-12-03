//! 历史：**类型 + SQL 文本**（真正的 `rusqlite` 连接在 `mojia-web`，见 docs/21 §6）。
//!
//! 为什么不把连接放 core：core 是"零 GTK、零 C 依赖"的纯逻辑层，SQLite 是平台细节；
//! 但 SQL 与行类型放这里，就能在没有数据库的环境里被检查（键名、列顺序、LIKE 写法）。

use serde::{Deserialize, Serialize};

/// 建表语句（WAL 由连接方负责 `PRAGMA journal_mode=WAL`）
pub const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS urls (
        id INTEGER PRIMARY KEY,
        url TEXT NOT NULL UNIQUE,
        title TEXT NOT NULL DEFAULT '',
        visit_count INTEGER NOT NULL DEFAULT 0,
        last_visit INTEGER NOT NULL
     )",
    "CREATE TABLE IF NOT EXISTS visits (
        url_id INTEGER NOT NULL,
        at INTEGER NOT NULL
     )",
    "CREATE INDEX IF NOT EXISTS urls_last ON urls(last_visit DESC)",
    "CREATE INDEX IF NOT EXISTS visits_at ON visits(at)",
];

/// 记录一次访问：URL 存在就累加，否则插入
pub const UPSERT_URL: &str = "INSERT INTO urls (url, title, visit_count, last_visit)
     VALUES (?1, ?2, 1, ?3)
     ON CONFLICT(url) DO UPDATE SET
        title = CASE WHEN excluded.title = '' THEN urls.title ELSE excluded.title END,
        visit_count = urls.visit_count + 1,
        last_visit = excluded.last_visit";

pub const INSERT_VISIT: &str =
    "INSERT INTO visits (url_id, at) SELECT id, ?2 FROM urls WHERE url = ?1";

/// 面板列表 / 地址栏补全共用
pub const RECENT: &str = "SELECT url, title, visit_count, last_visit FROM urls
     ORDER BY last_visit DESC LIMIT ?1";

pub const SEARCH: &str = "SELECT url, title, visit_count, last_visit FROM urls
     WHERE url LIKE ?1 OR title LIKE ?1
     ORDER BY last_visit DESC LIMIT ?2";

pub const DELETE_URL: &str = "DELETE FROM urls WHERE id = ?1";

pub const DELETE_URL_BY_URL: &str = "DELETE FROM urls WHERE url = ?1";

pub const DELETE_RANGE: &str = "DELETE FROM urls WHERE last_visit BETWEEN ?1 AND ?2";

pub const CLEAR_ALL: &str = "DELETE FROM urls";

/// 清理早于某时间的记录（W6 的"清除历史"按天数用它）
pub const PRUNE_BEFORE: &str = "DELETE FROM urls WHERE last_visit < ?1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRow {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    pub last_visit: i64,
}

impl HistoryRow {
    pub fn display_title(&self) -> String {
        if self.title.trim().is_empty() {
            self.url.clone()
        } else {
            self.title.clone()
        }
    }
}

/// SQL 的 `LIKE` 参数（`%词%`，转义 `%`/`_`/`\`）
pub fn like_pattern(query: &str) -> String {
    let mut escaped = String::with_capacity(query.len() + 2);
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    format!("%{escaped}%")
}

/// 历史面板的分组标题：今天 / 昨天 / 具体日期（本地时区）
pub fn day_label(ts: i64, now: i64) -> String {
    let day = 86_400;
    let (ts_day, now_day) = (ts.div_euclid(day), now.div_euclid(day));
    match now_day - ts_day {
        0 => "今天".to_string(),
        1 => "昨天".to_string(),
        _ => {
            let date = chrono::DateTime::from_timestamp(ts, 0)
                .map(|utc| utc.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string());
            date.unwrap_or_else(|| "更早".to_string())
        }
    }
}

/// 当前 Unix 秒（写历史/书签都用它；单独拿出来方便测试注入）
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 面板里显示的站点名
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        url.to_string()
    } else {
        host.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_and_sql_are_sane() {
        for statement in SCHEMA {
            assert!(statement.contains("CREATE"));
        }
        assert!(UPSERT_URL.contains("ON CONFLICT(url)"));
        assert!(INSERT_VISIT.contains("SELECT id"));
        assert!(RECENT.contains("ORDER BY last_visit DESC"));
        assert!(DELETE_URL_BY_URL.contains("WHERE url = ?1"));
        for sql in [RECENT, SEARCH] {
            assert!(sql.contains("url, title, visit_count, last_visit"), "{sql}");
        }
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("a%b_c\\d"), "%a\\%b\\_c\\\\d%");
        assert_eq!(like_pattern("rust"), "%rust%");
    }

    #[test]
    fn day_labels() {
        let now = 1_700_000_000;
        assert_eq!(day_label(now - 60, now), "今天");
        assert_eq!(day_label(now - 86_400, now), "昨天");
        let older = day_label(now - 10 * 86_400, now);
        assert!(older.chars().filter(|c| *c == '-').count() == 2, "{older}");
    }

    #[test]
    fn host_of_strips_scheme_and_path() {
        assert_eq!(host_of("https://a.b/c?d=1"), "a.b");
        assert_eq!(host_of("mojia://start"), "start");
        assert_eq!(host_of(""), "");
    }

    #[test]
    fn display_title_falls_back() {
        let row = HistoryRow {
            url: "https://a.b/".into(),
            title: "  ".into(),
            visit_count: 1,
            last_visit: 0,
        };
        assert_eq!(row.display_title(), "https://a.b/");
    }
}
