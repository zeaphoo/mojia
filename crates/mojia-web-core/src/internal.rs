//! 内部页（`mojia://` 协议）。
//!
//! 内容放在 core：**只是字符串**，可单测、可离线预览；真正的协议注册在
//! `mojia-web-engine`（`WebContext::register_uri_scheme("mojia", …)`）。
//!
//! W2 只有两页：`mojia://start`（快速拨号）和 `mojia://about`（版本/后端/快捷键）。

pub struct InternalPage {
    pub mime: &'static str,
    pub body: String,
}

pub const SCHEME: &str = "mojia";
pub const START: &str = "mojia://start";
pub const ABOUT: &str = "mojia://about";

/// 快速拨号条目（标题、URL、颜色）
const DIALS: &[(&str, &str, &str)] = &[
    ("Example", "https://example.com/", "#1a73e8"),
    ("DuckDuckGo", "https://duckduckgo.com/", "#de5833"),
    ("Wikipedia", "https://en.wikipedia.org/", "#54595d"),
    ("docs.rs", "https://docs.rs/", "#b7410e"),
    ("GNOME GitLab", "https://gitlab.gnome.org/", "#f57900"),
    ("起始页", "mojia://start", "#33c1a1"),
];

pub fn page(uri: &str) -> Option<InternalPage> {
    match uri {
        START => Some(InternalPage {
            mime: "text/html",
            body: start_page(),
        }),
        ABOUT => Some(InternalPage {
            mime: "text/html",
            body: about_page(),
        }),
        _ => None,
    }
}

/// 支持的内部页（命令面板/补全里列出来用）
pub fn pages() -> &'static [(&'static str, &'static str)] {
    &[(START, "起始页"), (ABOUT, "关于 mojia-web")]
}

fn start_page() -> String {
    let mut cards = String::new();
    for (title, href, color) in DIALS {
        cards.push_str(&format!(
            r#"<a class="dial" href="{href}"><span class="dot" style="background:{color}"></span>{title}</a>"#
        ));
    }
    shell(
        "起始页",
        &format!(
            r#"<h1>mojia-web</h1>
  <div class="grid">{cards}</div>
  <p class="hint">地址栏支持网址 / 搜索词 / 本地路径 / <code>:命令</code>；
     <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> 搜索标签页，<kbd>F2</kbd> 打开命令面板。</p>"#
        ),
    )
}

fn about_page() -> String {
    shell(
        "关于",
        &format!(
            r#"<h1>mojia-web</h1>
  <table>
    <tr><th>版本</th><td>{}</td></tr>
    <tr><th>引擎绑定</th><td>webkit6（WebKitGTK 6.0）</td></tr>
    <tr><th>UI</th><td>GTK4（手写 CSS，不用 libadwaita）</td></tr>
    <tr><th>分层</th><td>core（纯逻辑）/ engine（WebKit）/ ui（GTK4）</td></tr>
  </table>
  <h2>常用键位</h2>
  <table>
    <tr><th>Ctrl+T / Ctrl+W</th><td>新建 / 关闭标签</td></tr>
    <tr><th>Ctrl+Tab / Ctrl+Shift+Tab</th><td>下一个 / 上一个标签</td></tr>
    <tr><th>Ctrl+Shift+E</th><td>搜索标签页</td></tr>
    <tr><th>Ctrl+Shift+O</th><td>书签面板</td></tr>
    <tr><th>Ctrl+H</th><td>历史面板</td></tr>
    <tr><th>Ctrl+= / Ctrl+- / Ctrl+0</th><td>放大 / 缩小 / 恢复</td></tr>
    <tr><th>Alt+← / Alt+→</th><td>后退 / 前进</td></tr>
    <tr><th>F2</th><td>命令面板</td></tr>
  </table>"#,
            env!("CARGO_PKG_VERSION")
        ),
    )
}

fn shell(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{
    margin: 0; min-height: 100vh; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 20px;
    font-family: system-ui, "Noto Sans CJK SC", sans-serif;
    background: Canvas; color: CanvasText;
  }}
  h1 {{ font-size: 22px; font-weight: 600; margin: 0; opacity: .9; }}
  h2 {{ font-size: 15px; font-weight: 600; margin: 18px 0 6px; opacity: .8; }}
  .grid {{ display: grid; grid-template-columns: repeat(3, minmax(120px, 190px)); gap: 12px; }}
  .dial {{
    display: flex; align-items: center; gap: 10px; padding: 14px 16px;
    border-radius: 12px; text-decoration: none; color: inherit;
    background: color-mix(in srgb, CanvasText 6%, transparent);
  }}
  .dial:hover {{ background: color-mix(in srgb, CanvasText 12%, transparent); }}
  .dot {{ width: 10px; height: 10px; border-radius: 999px; flex: none; }}
  .hint {{ font-size: 13px; opacity: .6; max-width: 560px; text-align: center; }}
  table {{ border-collapse: collapse; font-size: 13px; }}
  th {{ text-align: left; font-weight: 600; padding: 4px 16px 4px 0; opacity: .8; }}
  td {{ padding: 4px 0; opacity: .75; }}
  kbd {{
    padding: 1px 5px; border-radius: 4px; font-size: 12px;
    background: color-mix(in srgb, CanvasText 10%, transparent);
  }}
  code {{ font-size: 12px; }}
</style></head>
<body>
  {body}
</body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_pages() {
        let start = page(START).expect("起始页");
        assert_eq!(start.mime, "text/html");
        assert!(start.body.contains("href=\"https://example.com/\""));

        let about = page(ABOUT).expect("关于页");
        assert!(about.body.contains("webkit6"));
    }

    #[test]
    fn unknown_page_is_none() {
        assert!(page("mojia://settings").is_none());
        assert!(page("https://example.com/").is_none());
    }

    #[test]
    fn pages_list_matches_handlers() {
        for (uri, _) in pages() {
            assert!(page(uri).is_some(), "{uri} 在列表里但没有页面");
        }
    }
}
