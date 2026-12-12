//! 类型判定与"类型"列的文案。
//!
//! 这里**不再问共享 MIME 数据库**（那是 gio 的 `g_content_type_get_description`）。
//! 代价是文案要自己维护；收益是 `mojia-files-core` 不再依赖 gio，也不必为一个
//! 标签去启动 GLib 的类型系统。常见类型给中文名，其余回落到 MIME 本身。

use super::{Entry, EntryKind};

/// 从 VFS 的 `EntryKind` 得到界面的 [`EntryKind`]。
pub fn kind_from_vfs(kind: mojia_vfs::EntryKind) -> EntryKind {
    match kind {
        mojia_vfs::EntryKind::Dir => EntryKind::Directory,
        mojia_vfs::EntryKind::File => EntryKind::File,
        mojia_vfs::EntryKind::Symlink => EntryKind::Symlink,
        mojia_vfs::EntryKind::Other => EntryKind::Other,
    }
}

/// 按文件名猜 MIME（`mime_guess` 只看扩展名，不读内容——和 Nautilus 的快速判定一致）。
pub fn guess_content_type(name: &str) -> Option<String> {
    mime_guess::from_path(name)
        .first_raw()
        .map(|mime| mime.to_string())
}

/// "类型"列的文字。
pub fn type_label(kind: EntryKind, content_type: Option<&str>, is_symlink: bool) -> String {
    if is_symlink {
        return "链接".to_string();
    }
    match kind {
        EntryKind::Directory => "文件夹".to_string(),
        EntryKind::Symlink => "链接".to_string(),
        EntryKind::Other => "特殊文件".to_string(),
        EntryKind::File => {
            let Some(content_type) = content_type else {
                return "未知类型".to_string();
            };
            describe(content_type)
        }
    }
}

/// MIME → 中文名。只覆盖常见的一批，其余给 `大类型（子类型）` 这种可读形式。
fn describe(content_type: &str) -> String {
    if let Some(label) = exact(content_type) {
        return label.to_string();
    }
    if let Some(rest) = content_type.strip_prefix("image/") {
        return format!("{} 图像", rest.to_uppercase());
    }
    if let Some(rest) = content_type.strip_prefix("audio/") {
        return format!("{} 音频", rest.to_uppercase());
    }
    if let Some(rest) = content_type.strip_prefix("video/") {
        return format!("{} 视频", rest.to_uppercase());
    }
    if let Some(rest) = content_type.strip_prefix("text/") {
        return format!("{} 文本", rest);
    }
    content_type.to_string()
}

fn exact(content_type: &str) -> Option<&'static str> {
    Some(match content_type {
        "inode/directory" => "文件夹",
        "text/plain" => "纯文本文档",
        "text/html" => "HTML 文档",
        "text/markdown" => "Markdown 文档",
        "application/pdf" => "PDF 文档",
        "application/json" => "JSON 文档",
        "application/zip" => "ZIP 归档",
        "application/x-tar" => "Tar 归档",
        "application/gzip" => "Gzip 压缩包",
        "application/x-xz" => "XZ 压缩包",
        "application/x-7z-compressed" => "7z 压缩包",
        "application/x-rar" => "RAR 压缩包",
        "application/vnd.debian.binary-package" => "Debian 软件包",
        "application/x-executable" => "可执行文件",
        "application/x-sharedlib" => "共享库",
        "image/png" => "PNG 图像",
        "image/jpeg" => "JPEG 图像",
        "image/gif" => "GIF 图像",
        "image/webp" => "WebP 图像",
        "image/svg+xml" => "SVG 图像",
        "audio/mpeg" => "MP3 音频",
        "audio/flac" => "FLAC 音频",
        "audio/ogg" => "Ogg 音频",
        "video/mp4" => "MP4 视频",
        "video/webm" => "WebM 视频",
        _ => return None,
    })
}

/// 图标名：先按类型，再按 MIME 大类。返回的是 freedesktop 主题名。
pub fn icon_names(kind: EntryKind, content_type: Option<&str>, is_symlink: bool) -> Vec<String> {
    if is_symlink {
        return vec!["emblem-symbolic-link".to_string()];
    }
    match kind {
        EntryKind::Directory => return vec!["folder".to_string()],
        EntryKind::Symlink => return vec!["emblem-symbolic-link".to_string()],
        EntryKind::Other => return vec!["text-x-generic".to_string()],
        EntryKind::File => {}
    }
    let Some(content_type) = content_type else {
        return vec!["text-x-generic".to_string()];
    };
    let icon = if content_type.starts_with("image/") {
        "image-x-generic"
    } else if content_type.starts_with("audio/") {
        "audio-x-generic"
    } else if content_type.starts_with("video/") {
        "video-x-generic"
    } else if content_type.starts_with("font/") {
        "font-x-generic"
    } else if content_type == "application/pdf" {
        "x-office-document"
    } else if content_type.contains("zip")
        || content_type.contains("tar")
        || content_type.contains("compressed")
        || content_type.contains("archive")
    {
        "package-x-generic"
    } else if content_type.starts_with("text/") {
        "text-x-generic"
    } else {
        "application-x-generic"
    };
    vec![icon.to_string()]
}

/// 判定一条已经拿到 MIME 的条目（测试与 `info.rs` 共用）。
pub fn classify(entry: &Entry) -> String {
    type_label(entry.kind, entry.content_type.as_deref(), entry.is_symlink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_labelled() {
        assert_eq!(
            type_label(EntryKind::Directory, Some("inode/directory"), false),
            "文件夹"
        );
        assert_eq!(type_label(EntryKind::Directory, None, false), "文件夹");
    }

    #[test]
    fn symlinks_win_over_their_target() {
        assert_eq!(
            type_label(EntryKind::File, Some("text/plain"), true),
            "链接"
        );
    }

    #[test]
    fn common_types_have_chinese_names() {
        assert_eq!(
            type_label(EntryKind::File, Some("image/png"), false),
            "PNG 图像"
        );
        assert_eq!(
            type_label(EntryKind::File, Some("application/pdf"), false),
            "PDF 文档"
        );
        // 没收录的走大类
        assert_eq!(
            type_label(EntryKind::File, Some("image/tiff"), false),
            "TIFF 图像"
        );
        assert_eq!(type_label(EntryKind::File, None, false), "未知类型");
    }

    #[test]
    fn content_type_is_guessed_from_the_name() {
        assert_eq!(guess_content_type("a.png").as_deref(), Some("image/png"));
        assert_eq!(
            guess_content_type("a.tar.gz").as_deref(),
            Some("application/gzip")
        );
        assert!(guess_content_type("no-extension").is_none());
    }

    #[test]
    fn icons_follow_the_type() {
        assert_eq!(icon_names(EntryKind::Directory, None, false), ["folder"]);
        assert_eq!(
            icon_names(EntryKind::File, Some("image/png"), false),
            ["image-x-generic"]
        );
        assert_eq!(
            icon_names(EntryKind::File, Some("application/zip"), false),
            ["package-x-generic"]
        );
        assert_eq!(
            icon_names(EntryKind::File, None, true),
            ["emblem-symbolic-link"]
        );
    }
}
