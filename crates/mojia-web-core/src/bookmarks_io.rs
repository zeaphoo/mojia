//! 书签的导入/导出：Netscape Bookmark 格式（`<DT><A HREF=...>`）。
//!
//! 这是 Chrome/Firefox/Edge 都吃的"通用格式"，导出的文件直接拖进别的浏览器就能用。
//! 解析用一个手写扫描器（不引正则）：格式够简单，而 `regex` 在处理非法 HTML 时反而更难解释。

use crate::bookmarks::Bookmarks;

const HEADER: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
<!-- This is an automatically generated file. -->\n\
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
<TITLE>Bookmarks</TITLE>\n\
<H1>Bookmarks</H1>\n\
<DL><p>\n";

pub fn export_html(bookmarks: &Bookmarks) -> String {
    let mut out = String::from(HEADER);
    for bookmark in &bookmarks.items {
        out.push_str(&format!(
            "    <DT><A HREF=\"{}\" ADD_DATE=\"{}\">{}</A>\n",
            escape(&bookmark.url),
            bookmark.added,
            escape(&bookmark.display_title())
        ));
    }
    out.push_str("</DL><p>\n");
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportResult {
    pub added: usize,
    pub skipped: usize,
}

/// 导入：只认 `http/https/file/mojia` 等 http 系（`javascript:` 之类的链接直接跳过）
pub fn import_html(html: &str, bookmarks: &mut Bookmarks, now: u64) -> ImportResult {
    let mut result = ImportResult::default();
    for (url, title) in parse_links(html) {
        if !is_importable(&url) {
            result.skipped += 1;
            continue;
        }
        if bookmarks.add(&url, &title, now) {
            result.added += 1;
        } else {
            result.skipped += 1;
        }
    }
    result
}

fn is_importable(url: &str) -> bool {
    let lowered = url.to_ascii_lowercase();
    let scheme = lowered.split([':', '/']).next().unwrap_or_default();
    matches!(
        scheme,
        "http" | "https" | "file" | "about" | "mojia" | "view-source"
    )
}

/// 扫出 `(href, 文字)`；大小写不敏感，属性顺序随意
fn parse_links(html: &str) -> Vec<(String, String)> {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut cursor = 0;

    while let Some(rel) = lower[cursor..].find("<a ") {
        let start = cursor + rel;
        let Some(tag_end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag_end = start + tag_end_rel;
        let tag = &lower[start..=tag_end];

        let href = attr_value(tag, "href");
        let text_end_rel = lower[tag_end..].find("</a>");
        let text_end = text_end_rel
            .map(|rel| tag_end + rel)
            .unwrap_or(tag.len() + start);
        let raw_text = &html[(tag_end + 1).min(bytes.len())..text_end.min(bytes.len())];

        if let Some(href) = href {
            let title = strip_tags(raw_text).trim().to_string();
            out.push((href, title));
        }
        cursor = text_end.saturating_add(4);
        if cursor >= html.len() {
            break;
        }
    }
    out
}

fn attr_value(tag_lower: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=");
    let idx = tag_lower.find(&needle)? + needle.len();
    let rest = tag_lower.get(idx..)?;
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let body = &rest[1..];
        let end = body.find(quote)?;
        Some(decode_entities(&body[..end]))
    } else {
        let end = rest.find([' ', '>']).unwrap_or(rest.len());
        Some(decode_entities(&rest[..end]))
    }
}

fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
}

fn decode_entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bookmarks() -> Bookmarks {
        let mut bookmarks = Bookmarks::new();
        bookmarks.add("https://a.b/?x=1&y=2", "A & B", 100);
        bookmarks.add("https://c.d/", "中文标题 <tag>", 200);
        bookmarks
    }

    #[test]
    fn export_has_netscape_shape() {
        let html = export_html(&bookmarks());
        assert!(html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>"));
        assert!(html.contains("HREF=\"https://a.b/?x=1&amp;y=2\""));
        assert!(html.contains("A &amp; B"));
        assert!(html.ends_with("</DL><p>\n"));
    }

    #[test]
    fn export_import_roundtrip() {
        let html = export_html(&bookmarks());
        let mut imported = Bookmarks::new();
        let result = import_html(&html, &mut imported, 1);
        assert_eq!(result.added, 2);
        assert_eq!(result.skipped, 0);
        assert_eq!(imported.items[0].url, "https://a.b/?x=1&y=2");
        assert_eq!(imported.items[0].title, "A & B");
        assert_eq!(imported.items[1].title, "中文标题 <tag>");
    }

    #[test]
    fn import_skips_duplicates_and_bad_schemes() {
        let mut existing = bookmarks();
        let html = format!(
            "<DL><DT><A HREF=\"https://a.b/?x=1&y=2\">dup</A>\n\
             <DT><A HREF=\"javascript:alert(1)\">bad</A>\n\
             <DT><A HREF=\"https://new.one/\">new</A>\n"
        );
        let result = import_html(&html, &mut existing, 5);
        assert_eq!(result.added, 1);
        assert_eq!(result.skipped, 2);
        assert!(existing.contains("https://new.one/"));
        assert!(!existing.contains("javascript:alert(1)"));
    }

    #[test]
    fn parser_handles_attribute_order_and_single_quotes() {
        let html = "<a target=_blank href='https://x.y/z' ADD_DATE=1>Hi <b>there</b></a>";
        let mut bookmarks = Bookmarks::new();
        let result = import_html(html, &mut bookmarks, 1);
        assert_eq!(result.added, 1);
        assert_eq!(bookmarks.items[0].url, "https://x.y/z");
        assert_eq!(bookmarks.items[0].title, "Hi there");
    }

    #[test]
    fn garbage_input_is_survivable() {
        let mut bookmarks = Bookmarks::new();
        assert_eq!(import_html("<a href=", &mut bookmarks, 1).added, 0);
        assert_eq!(import_html("", &mut bookmarks, 1).added, 0);
        assert_eq!(import_html("just text", &mut bookmarks, 1).added, 0);
    }
}
