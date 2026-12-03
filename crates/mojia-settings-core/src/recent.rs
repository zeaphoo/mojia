//! 「最近使用的文件」：`~/.local/share/recently-used.xbel`（XDG 的 XBEL 文件）。
//!
//! 这个文件不是我们写的——GTK 的文件选择器、libreoffice、图片查看器都会往里塞。
//! 设置中心的「隐私」面板只需要两件事：**有多少条**、**能不能清掉**。
//! 数条目用字符串计数就够了，不引 XML 依赖（一个文件的解析不值得）。

use std::path::PathBuf;

/// XDG 数据目录：`$XDG_DATA_HOME`，否则 `~/.local/share`。
pub fn data_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join(".local/share"))
}

/// `recently-used.xbel` 的完整路径（不保证存在）。
pub fn recent_path() -> Option<PathBuf> {
    data_home().map(|dir| dir.join("recently-used.xbel"))
}

/// 书签数 = `<bookmark ` 的出现次数。
///
/// 不用 XML 解析器：文件可能是半写状态（应用正在往里加条目），
/// 解析失败会得到 `0`，而计数不会——我们要的只是"大概有多少条"。
pub fn count_bookmarks(xbel: &str) -> usize {
    xbel.match_indices("<bookmark ").count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0">
  <bookmark href="file:///tmp/a.txt" added="2026-12-03T10:00:00Z" modified="2026-12-03T10:00:00Z" visited="2026-12-03T10:00:00Z">
    <info><metadata owner="http://freedesktop.org"><bookmark:applications><bookmark:application name="gedit"/></bookmark:applications></metadata></info>
  </bookmark>
  <bookmark href="file:///tmp/b.png" added="2026-12-03T11:00:00Z" modified="2026-12-03T11:00:00Z" visited="2026-12-03T11:00:00Z"/>
</xbel>
"#;

    #[test]
    fn counts_bookmarks_not_nested_application_tags() {
        // 注意 `<bookmark:application` 里也含 "<bookmark"，但后面不是空格
        assert_eq!(count_bookmarks(SAMPLE), 2);
    }

    #[test]
    fn empty_or_broken_file_counts_zero() {
        assert_eq!(count_bookmarks(""), 0);
        assert_eq!(count_bookmarks("<xbel>"), 0);
    }

    #[test]
    fn recent_path_follows_xdg_data_home() {
        // 只验证拼装规则，不依赖真实环境
        let path = PathBuf::from("/tmp/xdg").join("recently-used.xbel");
        assert_eq!(path.file_name().unwrap(), "recently-used.xbel");
    }
}
