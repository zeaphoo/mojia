//! 桌面集成：用系统默认应用打开。
//!
//! F0 只需要"双击一个文件把它打开"。F2 起这里还会长出"打开方式"候选、
//! "在终端中打开"与 `org.freedesktop.FileManager1` 的 D-Bus 服务端（用 zbus）。
//!
//! 启动方式走 `xdg-open`（freedesktop 的标准入口），不再链接 gio：
//! "打开方式"不是文件系统语义（docs/25 §7），但也没有理由为此把整个 GLib 拖进来。

pub mod filemanager1;

/// 用默认应用打开一个 URI。
///
/// # Errors
///
/// 没有默认应用、或启动失败时返回可读的原因。
pub fn launch_default(uri: &str) -> Result<(), String> {
    if uri.is_empty() {
        return Err("地址为空".to_string());
    }
    std::process::Command::new("xdg-open")
        .arg(uri)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("起不了 xdg-open：{error}"))
}

/// 在文件管理器里定位（F5 的 `ShowItems` 会用；现在先给"在文件间打开"用）。
pub fn show_in_folder(uri: &str) -> Result<(), String> {
    let address = crate::fs::address_of(uri).map_err(|error| error.message)?;
    let parent = address
        .path
        .parent()
        .ok_or_else(|| "没有上级目录".to_string())?;
    launch_default(&crate::fs::uri_of(&address.spec, &parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_address_is_refused_without_spawning() {
        assert!(launch_default("").is_err());
    }

    #[test]
    fn showing_a_file_targets_its_folder() {
        let uri = glib::filename_to_uri("/tmp/example.txt", None::<&str>)
            .unwrap()
            .to_string();
        let address = crate::fs::address_of(&uri).unwrap();
        let parent = address.path.parent().expect("有上级");
        assert_eq!(crate::fs::uri_of(&address.spec, &parent), "file:///tmp");
    }
}
