//! 地址：解析用户输入、算出显示名、面包屑。
//!
//! 一个 [`Location`] 就是一个 URI + 显示名 + 种类。**不做**相对路径到 URI 的猜测以外
//! 的魔法：命令行/地址栏输入先经 [`Location::parse`]，没通过校验的字符串不会进入枚举。

use std::path::{Path, PathBuf};

/// 这个地址是哪一类位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationKind {
    /// 普通文件夹（本地或 gvfs 挂载）。
    Folder,
    /// `trash:///`：回收站。
    Trash,
    /// `recent:///`：最近使用（F6）。
    Recent,
    /// 搜索结果的虚拟位置（F2）。
    Search,
}

/// 一个可导航的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    uri: String,
    name: String,
    kind: LocationKind,
}

/// 面包屑的一节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    /// 点它要去的地址。
    pub uri: String,
    /// 显示文字（根与主目录用中文名）。
    pub label: String,
    /// 折叠标记：中间的祖先被收起来了，点它回到 `uri`。
    pub is_ellipsis: bool,
}

/// 地址解析失败的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LocationError {
    /// 输入为空。
    #[error("地址为空")]
    Empty,
    /// 不支持的 URI 方案。
    #[error("不支持的地址协议：{0}")]
    UnsupportedScheme(String),
    /// 取不到当前目录（相对路径需要它）。
    #[error("无法确定当前目录")]
    NoCurrentDir,
}

impl Location {
    /// 主目录；取不到时退回文件系统根。
    pub fn home() -> Self {
        let path = glib::home_dir();
        if path.as_os_str().is_empty() {
            return Self::for_path(Path::new("/"));
        }
        Self::for_path(&path)
    }

    /// 从 URI 构造（拖放、D-Bus 请求、历史记录都从这里进来）。
    pub fn for_uri(uri: &str) -> Self {
        if let Some((kind, name)) = virtual_location(uri) {
            return Self {
                uri: uri.to_string(),
                name,
                kind,
            };
        }
        if uri.starts_with("file://") {
            if let Ok((path, _host)) = glib::filename_from_uri(uri) {
                return Self {
                    uri: uri.to_string(),
                    name: display_name_for_path(&path),
                    kind: LocationKind::Folder,
                };
            }
        }
        let name = uri
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|tail| !tail.is_empty() && !tail.contains("://"))
            .map(str::to_string)
            .unwrap_or_else(|| uri.to_string());
        Self {
            uri: uri.to_string(),
            name,
            kind: LocationKind::Folder,
        }
    }

    /// 从本地路径构造。
    pub fn for_path(path: &Path) -> Self {
        let uri = glib::filename_to_uri(path, None::<&str>)
            .map(|uri| uri.to_string())
            .unwrap_or_else(|_| path.display().to_string());
        Self {
            uri,
            name: display_name_for_path(path),
            kind: LocationKind::Folder,
        }
    }

    /// 解析用户给的地址：`~`、相对路径、`file://`、`trash://`。
    ///
    /// # Errors
    ///
    /// 空输入、不支持的协议、取不到当前目录。
    pub fn parse(input: &str) -> Result<Self, LocationError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(LocationError::Empty);
        }
        if let Some(rest) = input.strip_prefix("~/") {
            let mut path = glib::home_dir();
            path.push(rest);
            return Ok(Self::for_path(&path));
        }
        if input == "~" {
            return Ok(Self::home());
        }
        if input.contains("://") {
            let scheme = input.split("://").next().unwrap_or_default();
            let supported = matches!(
                scheme,
                "file"
                    | "trash"
                    | "recent"
                    | "search"
                    | "smb"
                    | "sftp"
                    | "ftp"
                    | "dav"
                    | "davs"
                    | "mtp"
                    | "network"
                    | "afc"
                    | "gphoto2"
                    | "nfs"
            );
            if !supported {
                return Err(LocationError::UnsupportedScheme(scheme.to_string()));
            }
            return Ok(Self::for_uri(input));
        }
        let path = Path::new(input);
        let absolute: PathBuf = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|_| LocationError::NoCurrentDir)?
                .join(path)
        };
        Ok(Self::for_path(&absolute))
    }

    /// 地址本身。
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// 显示名（根、主目录、回收站用中文名）。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 种类。
    pub fn kind(&self) -> LocationKind {
        self.kind
    }

    /// 这个位置现在是否存在（远程 URI 会触发一次查询）。
    pub fn exists(&self) -> bool {
        crate::fs::shared()
            .map(|fs| fs.exists(&self.uri))
            .unwrap_or(false)
    }

    /// 是不是文件系统根。
    pub fn is_root(&self) -> bool {
        self.uri == "file:///"
    }

    /// 上一级。纯地址运算，**不查文件系统**（面包屑要能离线算）。
    pub fn parent(&self) -> Option<Self> {
        if self.kind == LocationKind::Trash {
            return Some(Self::for_path(Path::new("/")));
        }
        let address = crate::fs::address_of(&self.uri).ok()?;
        let parent = address.path.parent()?;
        Some(Self::for_uri(&crate::fs::uri_of(&address.spec, &parent)))
    }

    /// 面包屑：从根到当前，超过 `max` 节时中间折叠成 `…`。
    ///
    /// 虚拟位置（回收站、最近使用）没有有意义的祖先，只有自己一节。
    pub fn crumbs(&self, max: usize) -> Vec<Crumb> {
        if max == 0 {
            return Vec::new();
        }
        if !matches!(self.kind, LocationKind::Folder) {
            return vec![Crumb {
                uri: self.uri.clone(),
                label: self.name.clone(),
                is_ellipsis: false,
            }];
        }
        let mut chain = vec![self.clone()];
        let mut cursor = self.clone();
        while let Some(parent) = cursor.parent() {
            if chain.len() > 256 {
                break;
            }
            chain.push(parent.clone());
            cursor = parent;
        }
        chain.reverse();
        // 主目录以上的部分不显示（Nautilus 也是这样）：`/home/u/文档` → `主目录 › 文档`。
        if let Some(trimmed) = trim_to_home(&chain) {
            chain = trimmed;
        }
        let crumb = |location: &Self| Crumb {
            uri: location.uri().to_string(),
            label: location.name().to_string(),
            is_ellipsis: false,
        };
        if chain.len() <= max {
            return chain.iter().map(crumb).collect();
        }
        if max == 1 {
            return vec![crumb(self)];
        }
        if max == 2 {
            return vec![ellipsis(&chain[chain.len() - 2]), crumb(self)];
        }
        let tail_start = chain.len() - (max - 2);
        let mut crumbs = Vec::with_capacity(max);
        crumbs.push(crumb(&chain[0]));
        crumbs.push(ellipsis(&chain[tail_start - 1]));
        crumbs.extend(chain[tail_start..].iter().map(crumb));
        crumbs
    }
}

/// 这个位置是不是目录（查不到时按"不是"处理，让调用方去开上级目录）。
pub fn is_directory(location: &Location) -> bool {
    crate::fs::shared()
        .map(|fs| fs.is_dir(location.uri()))
        .unwrap_or(false)
}

/// 把绝对路径转成 `file://` URI（剪贴板里常常只有纯文本路径）。
///
/// # Errors
///
/// 不是绝对路径、或含有 `\0`。
pub fn uri_from_path(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    glib::filename_to_uri(path, None::<&str>)
        .ok()
        .map(|uri| uri.to_string())
}

/// 地址栏补全的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// 选中后填进地址栏的完整字符串。
    pub fill: String,
    /// 列表里显示的文字（文件名，目录带 `/`）。
    pub label: String,
    /// 是不是目录（选中后继续补全它）。
    pub is_dir: bool,
}

/// 给地址栏做补全：`~/doc`、`/usr/sh`、`/tmp/a b/` 这类输入。
///
/// 只处理本地路径与 `file://`；远程 URI（`smb://` 等）留给 F5 —— 那需要异步枚举，
/// 而补全是按键级操作，不能等 IO。
///
/// # 返回
///
/// 目录优先、按 collate 排序，最多 `limit` 项；输入不合理时返回空表。
pub fn complete(input: &str, limit: usize) -> Vec<Completion> {
    if limit == 0 {
        return Vec::new();
    }
    let input = input.trim();
    if input.contains("://") && !input.starts_with("file://") {
        return Vec::new();
    }
    let input = input.strip_prefix("file://").unwrap_or(input);
    // `~` 展开（只展开开头那个）
    let expanded: String = if input == "~" {
        glib::home_dir().to_string_lossy().into_owned()
    } else if let Some(rest) = input.strip_prefix("~/") {
        let mut path = glib::home_dir();
        path.push(rest);
        path.to_string_lossy().into_owned()
    } else {
        input.to_string()
    };

    // 拆成"目录 + 前缀"：`/usr/sh` → ("/usr/", "sh")；`/usr/` → ("/usr/", "")
    let (dir_part, prefix) = match expanded.rfind('/') {
        Some(index) => (&expanded[..=index], &expanded[index + 1..]),
        None => ("", expanded.as_str()),
    };
    let dir_path = if dir_part.is_empty() {
        std::env::current_dir().unwrap_or_else(|_| glib::home_dir())
    } else {
        PathBuf::from(dir_part)
    };
    let Ok(entries) = std::fs::read_dir(&dir_path) else {
        return Vec::new();
    };

    let prefix_lower = prefix.to_lowercase();
    let mut matches: Vec<(bool, glib::FilenameCollationKey, Completion)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') || prefix.starts_with('.') {
            let name_lower = name.to_lowercase();
            if prefix.is_empty() || name_lower.starts_with(&prefix_lower) {
                let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
                matches.push((
                    is_dir,
                    name.as_str().into(),
                    Completion {
                        fill: format!("{dir_part}{name}{}", if is_dir { "/" } else { "" }),
                        label: format!("{name}{}", if is_dir { "/" } else { "" }),
                        is_dir,
                    },
                ));
            }
        }
    }
    // 目录优先，再按 locale 折叠密钥；空前缀时也把条目排得像列表视图一样。
    matches.sort_by(|(a_dir, a_key, _), (b_dir, b_key, _)| {
        b_dir.cmp(a_dir).then_with(|| a_key.cmp(b_key))
    });
    matches
        .into_iter()
        .take(limit)
        .map(|(_, _, completion)| completion)
        .collect()
}

/// 命令行参数 → 要显示的目录。
///
/// 参数可能是目录，也可能是文件（`mojia-files ~/notes.txt` 应当打开它所在的目录）。
/// 判定用 gio 的类型查询，远程 URI 也适用。
///
/// # Errors
///
/// 同 [`Location::parse`]；另外文件查询失败时按"当目录用"处理（让枚举去报错）。
pub fn resolve_argument(input: &str) -> Result<Location, LocationError> {
    let location = Location::parse(input)?;
    if location.kind != LocationKind::Folder {
        return Ok(location);
    }
    // 查不到（不存在/没权限）按目录处理，让枚举去报错。
    let is_directory = crate::fs::shared()
        .map(|fs| fs.is_dir(location.uri()))
        .unwrap_or(true);
    if is_directory {
        return Ok(location);
    }
    Ok(location.parent().unwrap_or(location))
}

/// `chain` 里出现主目录、且它前面还有祖先时，返回从主目录开始的切片。
fn trim_to_home(chain: &[Location]) -> Option<Vec<Location>> {
    let home_uri = glib::filename_to_uri(glib::home_dir(), None::<&str>)
        .map(|uri| uri.to_string())
        .unwrap_or_default();
    let index = chain
        .iter()
        .position(|location| location.uri() == home_uri)?;
    (index > 0).then(|| chain[index..].to_vec())
}

fn ellipsis(hidden_ancestor: &Location) -> Crumb {
    Crumb {
        uri: hidden_ancestor.uri().to_string(),
        label: "…".to_string(),
        is_ellipsis: true,
    }
}

/// `trash:///` 这类虚拟位置的种类与名字。
fn virtual_location(uri: &str) -> Option<(LocationKind, String)> {
    let trimmed = uri.trim_end_matches('/');
    match trimmed {
        "trash:" | "trash:/" => Some((LocationKind::Trash, "回收站".to_string())),
        "recent:" | "recent:/" => Some((LocationKind::Recent, "最近使用".to_string())),
        "search:" | "search:/" => Some((LocationKind::Search, "搜索".to_string())),
        _ => None,
    }
}

/// 本地路径的显示名：`/` → 文件系统，主目录 → 主目录，其余用末节。
fn display_name_for_path(path: &Path) -> String {
    if path == Path::new("/") {
        return "文件系统".to_string();
    }
    if path == glib::home_dir() {
        return "主目录".to_string();
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_path_sets_name_and_parent() {
        let location = Location::parse("/tmp").expect("/tmp 应当能解析");
        assert_eq!(location.name(), "tmp");
        assert_eq!(location.kind(), LocationKind::Folder);
        let parent = location.parent().expect("/tmp 有上一级");
        assert!(parent.is_root());
        assert_eq!(parent.name(), "文件系统");
        assert_eq!(parent.uri(), "file:///");
    }

    #[test]
    fn parse_rejects_empty_and_unknown_scheme() {
        assert_eq!(Location::parse("   "), Err(LocationError::Empty));
        assert_eq!(
            Location::parse("http://example.com"),
            Err(LocationError::UnsupportedScheme("http".into()))
        );
    }

    #[test]
    fn parse_tilde_expands_to_home() {
        let home = Location::home();
        let from_tilde = Location::parse("~").expect("~ 应当能解析");
        assert_eq!(from_tilde.uri(), home.uri());
        assert_eq!(from_tilde.name(), "主目录");
    }

    #[test]
    fn parse_trash_is_virtual() {
        let trash = Location::parse("trash:///").expect("回收站地址应当能解析");
        assert_eq!(trash.kind(), LocationKind::Trash);
        assert_eq!(trash.name(), "回收站");
    }

    #[test]
    fn plain_paths_become_uris() {
        assert_eq!(
            uri_from_path("/tmp/a b.txt").as_deref(),
            Some("file:///tmp/a%20b.txt")
        );
        assert_eq!(uri_from_path("relative/path"), None);
        assert_eq!(
            uri_from_path("/tmp/中文"),
            Some("file:///tmp/%E4%B8%AD%E6%96%87".to_string())
        );
    }

    #[test]
    fn completion_expands_tilde_and_lists_directories_first() {
        let dir = std::env::temp_dir().join(format!("mojia-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zeta-dir")).expect("建目录");
        std::fs::write(dir.join("alpha.txt"), b"x").expect("写文件");
        std::fs::write(dir.join("zeta.txt"), b"x").expect("写文件");

        let completions = complete(&format!("{}/z", dir.display()), 10);
        let labels: Vec<&str> = completions.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, vec!["zeta-dir/", "zeta.txt"], "目录优先");
        assert!(completions[0].is_dir);
        assert_eq!(
            completions[0].fill,
            format!("{}/zeta-dir/", dir.display()),
            "目录补全要带斜杠，好继续补全"
        );

        let everything = complete(&format!("{}/", dir.display()), 10);
        assert_eq!(everything.len(), 3);
        assert_eq!(everything[0].label, "zeta-dir/", "目录始终在前");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn completion_skips_hidden_unless_asked() {
        let dir =
            std::env::temp_dir().join(format!("mojia-complete-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        std::fs::write(dir.join(".bashrc"), b"x").expect("写文件");
        std::fs::write(dir.join("notes.txt"), b"x").expect("写文件");

        let plain = complete(&format!("{}/", dir.display()), 10);
        assert!(plain.iter().all(|c| !c.label.starts_with('.')));
        let hidden = complete(&format!("{}/.b", dir.display()), 10);
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].label, ".bashrc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn completion_is_empty_for_remote_and_broken_input() {
        assert!(complete("smb://nas/sha", 10).is_empty());
        assert!(complete("/nonexistent-mojia-dir/x", 10).is_empty());
        assert!(complete("/tmp", 0).is_empty());
    }

    #[test]
    fn resolve_argument_opens_the_folder_of_a_file() {
        let resolved = resolve_argument("/etc/hostname").expect("能解析");
        assert_eq!(resolved.uri(), "file:///etc");
    }

    #[test]
    fn resolve_argument_keeps_folders() {
        let resolved = resolve_argument("/etc").expect("能解析");
        assert_eq!(resolved.uri(), "file:///etc");
    }

    #[test]
    fn crumbs_fold_the_middle() {
        let location = Location::for_path(Path::new("/usr/share/icons/Adwaita"));
        let crumbs = location.crumbs(4);
        assert_eq!(crumbs.len(), 4);
        assert_eq!(crumbs[0].label, "文件系统");
        assert!(crumbs[1].is_ellipsis);
        assert_eq!(
            crumbs[1].uri, "file:///usr/share",
            "点 … 回到被折叠的那一层"
        );
        assert_eq!(crumbs[2].label, "icons");
        assert_eq!(crumbs[3].label, "Adwaita");
    }

    #[test]
    fn virtual_locations_have_a_single_crumb() {
        let trash = Location::parse("trash:///").expect("能解析");
        let crumbs = trash.crumbs(4);
        assert_eq!(crumbs.len(), 1);
        assert_eq!(crumbs[0].label, "回收站");
    }

    #[test]
    fn crumbs_start_at_home_so_the_home_ancestors_are_hidden() {
        let mut path = glib::home_dir();
        path.push("文档");
        let crumbs = Location::for_path(&path).crumbs(4);
        assert_eq!(
            crumbs.first().map(|crumb| crumb.label.as_str()),
            Some("主目录")
        );
        assert_eq!(crumbs.len(), 2);
    }

    #[test]
    fn crumbs_keep_short_chains_whole() {
        let crumbs = Location::for_path(Path::new("/usr/share")).crumbs(4);
        assert_eq!(crumbs.len(), 3);
        assert!(crumbs.iter().all(|crumb| !crumb.is_ellipsis));
        assert_eq!(crumbs.last().map(|c| c.label.as_str()), Some("share"));
    }
}
