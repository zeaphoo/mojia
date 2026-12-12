//! 桌面集成：用系统默认应用打开。
//!
//! F0 只需要"双击一个文件把它打开"。F2 起这里还会长出"打开方式"候选、
//! "在终端中打开"与 `org.freedesktop.FileManager1` 的 D-Bus 服务端（用 zbus）。

use gio::prelude::*;

pub mod filemanager1;

/// 用默认应用打开一个 URI。
///
/// # Errors
///
/// 没有默认应用、或启动失败时返回可读的原因。
pub fn launch_default(uri: &str) -> Result<(), String> {
    gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE)
        .map_err(|error| error.to_string())
}

/// 在文件管理器里定位（F5 的 `ShowItems` 会用；现在先给"在文件间打开"用）。
pub fn show_in_folder(uri: &str) -> Result<(), String> {
    let file = gio::File::for_uri(uri);
    let Some(parent) = file.parent() else {
        return Err("没有上级目录".to_string());
    };
    launch_default(&parent.uri())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_scheme_fails_without_spawning_anything() {
        // 不真的启动进程：这个协议没有默认应用，应当返回错误而不是 panic。
        let result = launch_default("mojia-nonexistent-scheme://nope");
        assert!(result.is_err());
    }

    #[test]
    fn showing_a_file_targets_its_folder() {
        let uri = glib::filename_to_uri("/tmp/example.txt", None::<&str>)
            .unwrap()
            .to_string();
        let parent = gio::File::for_uri(&uri).parent().expect("有上级");
        assert_eq!(parent.uri(), "file:///tmp");
    }
}
