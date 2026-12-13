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

/// 用 `mojia-text --hex` 打开一个本地文件（`docs/26` §9）。
///
/// 先找 `PATH` 里的 `mojia-text`，再退到「同一目录下的兄弟二进制」——
/// `cargo run` 时两个 crate 的二进制都在 `target/debug`，不装也能用
/// （与 `docs/22` §1095 的深链接处理同一个套路）。
///
/// # Errors
///
/// 两个候选都起不来时返回可读的原因（含每个候选的失败理由）。
pub fn launch_hex_viewer(path: &std::path::Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("路径为空".to_string());
    }
    let mut failures = Vec::new();
    for editor in editor_candidates() {
        let spawned = std::process::Command::new(&editor)
            .arg("--hex")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => return Ok(()),
            Err(error) => failures.push(format!("{}：{error}", editor.display())),
        }
    }
    Err(format!("起不了 mojia-text（{}）", failures.join("；")))
}

/// 编辑器候选：`PATH` → 兄弟二进制。
fn editor_candidates() -> Vec<std::path::PathBuf> {
    let mut candidates = vec![std::path::PathBuf::from("mojia-text")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("mojia-text"));
        }
    }
    candidates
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
    fn empty_path_is_refused_for_hex_viewer() {
        assert!(launch_hex_viewer(std::path::Path::new("")).is_err());
    }

    #[test]
    fn editor_candidates_try_path_then_sibling() {
        let candidates = editor_candidates();
        assert_eq!(candidates[0], std::path::PathBuf::from("mojia-text"));
        assert!(
            candidates.len() >= 2,
            "cargo run 时要能退到兄弟二进制（{:?}）",
            candidates
        );
        assert!(candidates[1].ends_with("mojia-text"));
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
