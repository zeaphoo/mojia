//! 地址栏：把用户敲进去的东西分类成「导航 / 搜索 / 本地文件 / 外链 / 内部命令」。
//!
//! 这是浏览器最容易被低估的一块：判错的后果不是"少一个功能"，而是**安全**问题
//! （粘贴 `javascript:` 直接执行）和**体验**问题（`localhost:3000` 被当成搜索词）。
//! 所以整块逻辑是纯函数，规则对着 docs/21 §5.7 的表格写成测试。
//!
//! 判定顺序（**顺序本身就是规则**）：
//!
//! 1. 空 → [`Action::Empty`]
//! 2. `:` 开头 → 内部命令（`Ctrl+L` 里敲 `:zoom 150`）
//! 3. 带 `://` 且 scheme 在白名单 → 规范化的 URL
//! 4. 带 `://` 但 scheme 不在白名单 → 搜索（**不执行**未知协议）
//! 5. 形如 `mailto:` / `magnet:` / `tel:` → 交给系统
//! 6. 像本地路径（`/`、`./`、`../`、`~/`）→ `file://`
//! 7. 像主机（`localhost`、IP、`a.b` 域名）→ 补 `http://`（本地）或 `https://`
//! 8. 其它 → 搜索

use url::Url;

/// 白名单：只有这些 scheme 我们自己在页面里打开
const WEB_SCHEMES: &[&str] = &["http", "https", "file", "about", "mojia", "view-source"];

/// 这些交给系统（`gio::AppInfo`），不在页面里打开
const EXTERNAL_SCHEMES: &[&str] = &["mailto", "magnet", "tel", "sms", "geo", "irc", "ircs", "ftp"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// 什么都不做（输入为空）
    Empty,
    /// 直接导航到（已规范化的）URL
    Navigate(String),
    /// 用搜索引擎搜
    Search { engine: String, query: String },
    /// 本地文件（已规范化的 `file://` URL）
    Local(String),
    /// 交给系统处理（`mailto:` 等）
    External(String),
    /// 内部命令（`:` 开头）
    Command(String),
}

impl Action {
    /// 状态栏/日志用的短描述
    pub fn describe(&self) -> String {
        match self {
            Self::Empty => "空输入".into(),
            Self::Navigate(url) => format!("导航 {url}"),
            Self::Search { engine, query } => format!("搜索[{engine}] {query}"),
            Self::Local(url) => format!("本地 {url}"),
            Self::External(url) => format!("交给系统 {url}"),
            Self::Command(cmd) => format!("命令 {cmd}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngine {
    pub name: String,
    /// 模板里用 `%s` 占位
    pub template: String,
}

impl SearchEngine {
    pub fn new(name: &str, template: &str) -> Self {
        Self {
            name: name.to_string(),
            template: template.to_string(),
        }
    }

    pub fn url_for(&self, query: &str) -> String {
        self.template.replace("%s", &encode_query(query))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngines {
    pub default: SearchEngine,
    pub all: Vec<SearchEngine>,
}

impl Default for SearchEngines {
    fn default() -> Self {
        let ddg = SearchEngine::new("ddg", "https://duckduckgo.com/?q=%s");
        Self {
            default: ddg.clone(),
            all: vec![ddg, SearchEngine::new("bing", "https://www.bing.com/search?q=%s")],
        }
    }
}

impl SearchEngines {
    pub fn url_for(&self, engine: &str, query: &str) -> String {
        self.all
            .iter()
            .find(|e| e.name == engine)
            .unwrap_or(&self.default)
            .url_for(query)
    }
}

/// 百分号编码：空格变 `%20`（不用 `+`，避免某些站点把 `+` 当字面量）
fn encode_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for byte in query.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn classify(input: &str, engines: &SearchEngines) -> Action {
    let input = input.trim();
    if input.is_empty() {
        return Action::Empty;
    }

    if let Some(cmd) = input.strip_prefix(':') {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return Action::Empty;
        }
        return Action::Command(cmd.to_string());
    }

    // 2.5：`view-source:` 是"外壳"，内层按普通规则判
    if let Some(inner) = input.strip_prefix("view-source:") {
        if let Action::Navigate(url) | Action::Local(url) = classify(inner, engines) {
            return Action::Navigate(format!("view-source:{url}"));
        }
        return search(engines, input);
    }

    // 3/4：带 `://` 的
    if input.contains("://") {
        let scheme = scheme_of(input).map(str::to_ascii_lowercase);
        let allowed = scheme
            .as_deref()
            .map(|s| WEB_SCHEMES.contains(&s))
            .unwrap_or(false);
        if allowed {
            if let Some(url) = normalize(input) {
                return Action::Navigate(url);
            }
        }
        // 未知/不可解析的 scheme：当搜索，绝不执行
        return search(engines, input);
    }

    // 5：`scheme:` 但没有 `//`（mailto:、magnet:?、tel:）
    if let Some(scheme) = bare_scheme(input) {
        let scheme = scheme.to_ascii_lowercase();
        if scheme == "file" {
            if let Some(url) = normalize(input) {
                return Action::Local(url);
            }
        } else if scheme == "about" || scheme == "mojia" {
            return Action::Navigate(input.to_string());
        } else if EXTERNAL_SCHEMES.contains(&scheme.as_str()) {
            return Action::External(input.to_string());
        } else {
            // `javascript:` / `data:` / `vbscript:` 之类：不执行、不当路径，只当搜索词
            return search(engines, input);
        }
    }

    // 6：本地路径
    if looks_like_path(input) {
        if let Some(url) = local_file_url(input) {
            return Action::Local(url);
        }
    }

    // 7：主机名 / localhost / IP
    if let Some(kind) = host_kind(input) {
        let scheme = match kind {
            HostKind::Local => "http",
            HostKind::Remote => "https",
        };
        if let Some(url) = normalize(&format!("{scheme}://{input}")) {
            return Action::Navigate(url);
        }
    }

    // 8：搜索
    search(engines, input)
}

fn search(engines: &SearchEngines, query: &str) -> Action {
    Action::Search {
        engine: engines.default.name.clone(),
        query: query.to_string(),
    }
}

fn normalize(input: &str) -> Option<String> {
    Url::parse(input).ok().map(|url| url.to_string())
}

/// `https://a` → `https`；没有 `://` 或 scheme 非法 → None
fn scheme_of(input: &str) -> Option<&str> {
    let idx = input.find("://")?;
    let scheme = &input[..idx];
    valid_scheme(scheme).then_some(scheme)
}

/// `mailto:a@b` → `mailto`；`example.com:8080/x` → None（那是 host:port，不是 scheme）
fn bare_scheme(input: &str) -> Option<&str> {
    let idx = input.find(':')?;
    // `:` 之后出现了 `/`、`?`、`#` 说明它属于路径，不是 scheme
    let rest = &input[idx + 1..];
    if rest.starts_with("//") {
        return None; // 交给 scheme_of
    }
    // `localhost:3000` / `example.com:8080/x`：冒号后面是端口，不是 scheme
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let after = &rest[digits..];
        if after.is_empty() || after.starts_with('/') || after.starts_with('?') || after.starts_with('#') {
            return None;
        }
    }

    let scheme = &input[..idx];
    if !valid_scheme(scheme) {
        return None;
    }
    // 带点的（`example.com`）当 host:port；真实的 scheme 极少带点
    if scheme.contains('.') {
        return None;
    }
    Some(scheme)
}

fn valid_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn looks_like_path(input: &str) -> bool {
    input.starts_with('/')
        || input.starts_with("./")
        || input.starts_with("../")
        || input.starts_with("~/")
}

fn local_file_url(input: &str) -> Option<String> {
    let expanded = if let Some(rest) = input.strip_prefix("~/") {
        let home = std::env::var("HOME").ok()?;
        format!("{home}/{rest}")
    } else {
        input.to_string()
    };
    let path = std::path::Path::new(&expanded);
    Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostKind {
    /// `localhost` / 环回 / `*.localhost`
    Local,
    /// 其它：默认按 https 试
    Remote,
}

fn host_kind(input: &str) -> Option<HostKind> {
    if input.chars().any(char::is_whitespace) {
        return None;
    }
    let host_port = input.split(['/', '?', '#']).next().unwrap_or(input);
    if host_port.is_empty() {
        return None;
    }
    // 去掉 userinfo
    let host_port = host_port.rsplit('@').next().unwrap_or(host_port);

    let (host, port) = split_port(host_port)?;
    if let Some(port) = port {
        if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if let Ok(n) = port.parse::<u32>() {
            if n == 0 || n > 65535 {
                return None;
            }
        } else {
            return None;
        }
    }

    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }

    if is_localhost(host) {
        return Some(HostKind::Local);
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Some(if is_loopback(host) {
            HostKind::Local
        } else {
            HostKind::Remote
        });
    }

    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    // 域名：每段非空、字符合法、末段是 ≥2 位纯字母（不是 IPv4 的那种 "1"）
    let ok_labels = labels
        .iter()
        .all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let tld = labels.last()?;
    if ok_labels && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()) {
        Some(HostKind::Remote)
    } else {
        None
    }
}

fn split_port(host_port: &str) -> Option<(&str, Option<&str>)> {
    // `[::1]:8080` / `[::1]`
    if let Some(rest) = host_port.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &host_port[..end + 2];
        let tail = &rest[end + 1..];
        return match tail.strip_prefix(':') {
            Some(port) => Some((host, Some(port))),
            None if tail.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match host_port.rsplit_once(':') {
        // 只有一个 `:` 才是 host:port（`a:b:c` 这种是 IPv6 没加方括号，交给 IpAddr 判失败）
        Some((host, port)) if !port.contains(':') => Some((host, Some(port))),
        _ => Some((host_port, None)),
    }
}

fn is_localhost(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

fn is_loopback(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engines() -> SearchEngines {
        SearchEngines::default()
    }

    fn nav(input: &str) -> String {
        match classify(input, &engines()) {
            Action::Navigate(url) => url,
            other => panic!("{input:?} 应该是 Navigate，实际 {other:?}"),
        }
    }

    fn searched(input: &str) -> String {
        match classify(input, &engines()) {
            Action::Search { query, .. } => query,
            other => panic!("{input:?} 应该是 Search，实际 {other:?}"),
        }
    }

    #[test]
    fn empty_input() {
        assert_eq!(classify("   ", &engines()), Action::Empty);
    }

    #[test]
    fn http_and_https_pass_through_normalized() {
        assert_eq!(nav("https://example.com"), "https://example.com/");
        assert_eq!(nav("http://a.b/c?d=1"), "http://a.b/c?d=1");
    }

    #[test]
    fn localhost_defaults_to_http() {
        assert_eq!(nav("localhost:3000"), "http://localhost:3000/");
        assert_eq!(nav("127.0.0.1:8080/x"), "http://127.0.0.1:8080/x");
        assert_eq!(nav("[::1]:8080"), "http://[::1]:8080/");
        assert_eq!(nav("app.localhost"), "http://app.localhost/");
    }

    #[test]
    fn domain_defaults_to_https() {
        assert_eq!(nav("example.com"), "https://example.com/");
        assert_eq!(nav("example.com/a/b?c=d#e"), "https://example.com/a/b?c=d#e");
        assert_eq!(nav("sub.example.co.uk"), "https://sub.example.co.uk/");
    }

    #[test]
    fn words_are_searched() {
        assert_eq!(searched("rust 生命周期"), "rust 生命周期");
        assert_eq!(searched("hello world"), "hello world");
    }

    #[test]
    fn search_url_encodes_query() {
        let e = engines();
        let url = e.url_for("ddg", "a b&c");
        assert_eq!(url, "https://duckduckgo.com/?q=a%20b%26c");
        // 未知引擎退回默认
        let fallback = e.url_for("nope", "x");
        assert!(fallback.starts_with("https://duckduckgo.com/"));
    }

    #[test]
    fn unknown_scheme_is_never_executed() {
        // 粘贴 `javascript:` 必须是搜索，不能执行
        assert!(matches!(
            classify("javascript:alert(1)", &engines()),
            Action::Search { .. }
        ));
        assert!(matches!(
            classify("data:text/html,<script>x</script>", &engines()),
            Action::Search { .. }
        ));
        // 带 `://` 的未知协议同理
        assert!(matches!(
            classify("steam://run/123", &engines()),
            Action::Search { .. }
        ));
    }

    #[test]
    fn external_schemes_go_to_the_system() {
        assert_eq!(
            classify("mailto:a@b.c", &engines()),
            Action::External("mailto:a@b.c".into())
        );
        assert_eq!(
            classify("magnet:?xt=urn:btih:abc", &engines()),
            Action::External("magnet:?xt=urn:btih:abc".into())
        );
    }

    #[test]
    fn local_paths_become_file_urls() {
        let Action::Local(url) = classify("/tmp/a b.md", &engines()) else {
            panic!("应该是 Local")
        };
        assert!(url.starts_with("file:///tmp/a%20b.md"), "{url}");

        let home = std::env::var("HOME").unwrap();
        let Action::Local(url) = classify("~/notes/x.md", &engines()) else {
            panic!("应该是 Local")
        };
        assert_eq!(url, format!("file://{home}/notes/x.md"));
    }

    #[test]
    fn about_and_mojia_are_internal() {
        assert_eq!(nav("about:blank"), "about:blank");
        assert_eq!(nav("mojia://start"), "mojia://start");
    }

    #[test]
    fn command_prefix() {
        assert_eq!(
            classify(":zoom 150", &engines()),
            Action::Command("zoom 150".into())
        );
    }

    #[test]
    fn port_boundaries() {
        // 端口非法 → 当搜索
        assert!(matches!(
            classify("example.com:99999", &engines()),
            Action::Search { .. }
        ));
        assert!(matches!(
            classify("example.com:abc", &engines()),
            Action::Search { .. }
        ));
    }

    #[test]
    fn not_host_like() {
        for input in ["foo", "a.b", "-x.com", "x.", "1.2.3", "例え.テスト"] {
            assert!(
                matches!(classify(input, &engines()), Action::Search { .. }),
                "{input:?} 不该被当成主机"
            );
        }
    }

    #[test]
    fn view_source_kept() {
        assert_eq!(
            nav("view-source:https://example.com/"),
            "view-source:https://example.com/"
        );
    }

    #[test]
    fn describe_is_human_readable() {
        assert!(classify("https://a.b", &engines())
            .describe()
            .starts_with("导航"));
    }
}
