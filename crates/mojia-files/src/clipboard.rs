//! 剪贴板：读写"文件列表"，与 Nautilus / Thunar / 终端互通。
//!
//! 写出去的格式（`gdk::ContentProvider::new_union`）：
//!
//! | MIME | 内容 |
//! |---|---|
//! | `text/uri-list` | `file:///a\nfile:///b`（通用格式，终端/编辑器都认）|
//! | `x-special/gnome-copied-files` | 首行 `copy` / `cut`，其后每行一个 URI（Nautilus 的私有格式）|
//!
//! 读进来只认 `GdkFileList`（GDK 会把 `text/uri-list` 反序列化成它）。
//! **"剪切"的语义不跨应用**：gtk-rs 0.11 没有绑定"按 MIME 读"的 API，
//! 所以只有在**我们自己**点了剪切时，粘贴才会是"移动"；别人剪的东西一律当复制 ——
//! 这个默认方向是故意的：宁可多留一份，也不误删用户的文件。

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

/// 剪贴板里的一批文件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardFiles {
    /// 文件 URI。
    pub uris: Vec<String>,
    /// 是否是"剪切"（只在自家剪切时成立，见模块注释）。
    pub cut: bool,
}

/// 进程内的"刚才剪切了哪些"标记。
#[derive(Debug, Clone, Default)]
pub struct CutMarker {
    uris: Rc<RefCell<Vec<String>>>,
}

impl CutMarker {
    /// 记下这次剪切。
    pub fn mark(&self, uris: &[String]) {
        *self.uris.borrow_mut() = uris.to_vec();
    }

    /// 清掉标记（复制、粘贴完成后都调）。
    pub fn clear(&self) {
        self.uris.borrow_mut().clear();
    }

    /// 这批 URI 是否正是我们刚才剪的那批。
    pub fn matches(&self, uris: &[String]) -> bool {
        let marked = self.uris.borrow();
        !marked.is_empty()
            && marked.len() == uris.len()
            && uris.iter().all(|uri| marked.contains(uri))
    }
}

/// 建一份"文件列表"内容提供者（剪贴板与拖拽共用）。
pub fn provider(uris: &[String], cut: bool) -> gtk::gdk::ContentProvider {
    let files: Vec<gtk::gio::File> = uris
        .iter()
        .map(|uri| gtk::gio::File::for_uri(uri))
        .collect();
    let file_list = gtk::gdk::FileList::from_array(&files);
    let uri_list: Vec<String> = files.iter().map(|file| file.uri().to_string()).collect();

    let mut gnome = String::from(if cut { "cut\n" } else { "copy\n" });
    for uri in &uri_list {
        gnome.push_str(uri);
        gnome.push('\n');
    }

    gtk::gdk::ContentProvider::new_union(&[
        gtk::gdk::ContentProvider::for_value(&file_list.to_value()),
        gtk::gdk::ContentProvider::for_bytes(
            "x-special/gnome-copied-files",
            &glib::Bytes::from(gnome.as_bytes()),
        ),
        gtk::gdk::ContentProvider::for_value(&uri_list.join("\n").to_value()),
    ])
}

/// 把一批文件写进剪贴板。
pub fn write(display: &gtk::gdk::Display, uris: &[String], cut: bool) {
    if let Err(error) = display.clipboard().set_content(Some(&provider(uris, cut))) {
        glib::g_warning!("mojia-files", "写剪贴板失败：{error}");
    }
}

/// 读剪贴板；没有文件时回调空表。
///
/// 先按 `GdkFileList` 读（GTK 应用、我们自己的 uri-list 都走这条）；
/// 读不到就退回纯文本，把里面的 `file://` URI 或绝对路径挑出来 ——
/// 这样从终端里"复制路径"再粘贴也能用（`xsel` 就是这种只给文本的客户端）。
pub fn read(display: &gtk::gdk::Display, on_files: impl FnOnce(ClipboardFiles) + 'static) {
    let clipboard = display.clipboard();
    let clipboard_for_fallback = clipboard.clone();
    clipboard.read_value_async(
        gtk::gdk::FileList::static_type(),
        glib::Priority::DEFAULT,
        gtk::gio::Cancellable::NONE,
        move |result| {
            let files = match result {
                Ok(value) => value
                    .get::<gtk::gdk::FileList>()
                    .map(|list| list.files())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            if !files.is_empty() {
                on_files(ClipboardFiles {
                    uris: files
                        .iter()
                        .map(|file| file.uri().to_string())
                        .filter(|uri| !uri.is_empty())
                        .collect(),
                    cut: false,
                });
                return;
            }
            // 退回纯文本：剪贴板数据在本地，等一次异步往返足够快。
            let on_files = std::cell::RefCell::new(Some(on_files));
            let send = std::rc::Rc::new(move |text: &str| {
                if let Some(callback) = on_files.borrow_mut().take() {
                    callback(ClipboardFiles {
                        uris: uris_from_text(text),
                        cut: false,
                    });
                }
            });
            clipboard_for_fallback.read_text_async(gtk::gio::Cancellable::NONE, move |result| {
                let text = result
                    .ok()
                    .flatten()
                    .map(|text| text.to_string())
                    .unwrap_or_default();
                send(&text);
            });
        },
    );
}

/// 从纯文本里挑出 URI/绝对路径（每行一个，忽略注释与空行）。
fn uris_from_text(text: &str) -> Vec<String> {
    let mut uris = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(uri) = line.strip_prefix("x-special/") {
            let _ = uri;
            continue;
        }
        if line.starts_with("file://") {
            uris.push(line.to_string());
        } else if let Some(uri) = mojia_files_core::location::uri_from_path(line) {
            uris.push(uri);
        }
    }
    // 去掉 x-special/gnome-copied-files 的首行标记（copy/cut）
    uris.retain(|uri| uri.starts_with("file://"));
    uris
}

/// 剪贴板里是否有东西可粘贴（不读内容，只问格式）。
pub fn has_files(display: &gtk::gdk::Display) -> bool {
    let formats = display.clipboard().formats();
    formats.contains_type(gtk::gdk::FileList::static_type())
}
