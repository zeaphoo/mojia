//! 同目录图片列表：`←`/`→` 翻页的数据来源。
//!
//! 两条规矩：
//!
//! 1. **只按后缀筛候选，不按后缀决定能不能解** —— 能不能解由 `decode::probe` 说；
//!    这里筛错了代价只是"多翻一张显示错误"，筛漏了代价是"图看不见了"，后者严重得多；
//! 2. **自然序**（`page2` 排在 `page10` 前面），与 Nautilus / eog 一致；
//!    纯字典序会让截图目录看起来是乱序的。

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::decode::Format;

#[derive(Debug, thiserror::Error)]
pub enum NavigateError {
    #[error("{0} 不是图片，也不是含有图片的目录")]
    NotImage(PathBuf),
    #[error("{path} 打不开：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// 一张图在当前目录里的位置。
#[derive(Clone, Debug, Default)]
pub struct Siblings {
    /// 同目录下所有"看起来是图片"的文件，自然序。
    pub entries: Vec<PathBuf>,
    /// 当前这张在 `entries` 里的下标（不在列表里时为 0，且列表可能为空）。
    pub index: usize,
}

impl Siblings {
    /// 只有这一张（剪贴板/`--annotate` 之类没有"目录上下文"的场景）。
    pub fn single(path: &Path) -> Self {
        Self {
            entries: vec![path.to_path_buf()],
            index: 0,
        }
    }

    pub fn current(&self) -> Option<&Path> {
        self.entries.get(self.index).map(PathBuf::as_path)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 相对当前位置的前/后第 `delta` 张；到头就停（不循环 —— 循环翻页时
    /// "看到最后一张"这件事会被藏起来，用户会一直翻下去）。
    pub fn peek(&self, delta: isize) -> Option<&Path> {
        if self.entries.is_empty() {
            return None;
        }
        let target = self.index as isize + delta;
        if target < 0 || target as usize >= self.entries.len() {
            return None;
        }
        self.entries.get(target as usize).map(PathBuf::as_path)
    }

    /// 真的移动（成功才改 `index`）。
    pub fn step(&mut self, delta: isize) -> Option<&Path> {
        self.peek(delta)?;
        self.index = (self.index as isize + delta) as usize;
        self.current()
    }

    /// "3 / 128"。
    pub fn position_text(&self) -> String {
        format!("{} / {}", self.index + 1, self.entries.len().max(1))
    }
}

/// 这个路径在后缀上像不像图片。
pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .and_then(Format::from_extension)
        .is_some()
}

/// 列出 `file` 的同目录图片并把游标放到 `file` 上。
///
/// 当前文件**一定**在列表里：即使后缀不认识（用户 `--annotate` 一个奇怪名字的
/// 临时文件），也要能翻页与显示序号。
pub fn siblings_of(file: &Path) -> Result<Siblings, NavigateError> {
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    let mut names = Vec::new();
    let read = std::fs::read_dir(dir).map_err(|source| NavigateError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in read.flatten() {
        let path = entry.path();
        if !is_image_path(&path) {
            continue;
        }
        if is_hidden(&path) {
            continue;
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        names.push(path);
    }
    let mut entries = sort_paths(names);
    let index = entries
        .iter()
        .position(|p| same_file(p, file))
        .unwrap_or_else(|| {
            // 不在列表里（后缀不认识/被隐藏）就插到正确的位置，别让序号变成 0/0
            let at = entries
                .iter()
                .position(|p| natural_path_cmp(p, file) == Ordering::Greater)
                .unwrap_or(entries.len());
            entries.insert(at, file.to_path_buf());
            at
        });
    Ok(Siblings { entries, index })
}

/// 目录 → 里面第一张图（按自然序）；没有就报错。
pub fn first_image_in(dir: &Path) -> Result<PathBuf, NavigateError> {
    let mut names = Vec::new();
    let read = std::fs::read_dir(dir).map_err(|source| NavigateError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in read.flatten() {
        let path = entry.path();
        if is_image_path(&path) && !is_hidden(&path) {
            names.push(path);
        }
    }
    sort_paths(names)
        .into_iter()
        .next()
        .ok_or_else(|| NavigateError::NotImage(dir.to_path_buf()))
}

/// 命令行参数 → 要打开的文件：文件就是它自己，目录取里面第一张图。
pub fn resolve_target(arg: &Path) -> Result<PathBuf, NavigateError> {
    let meta = std::fs::metadata(arg).map_err(|source| NavigateError::Io {
        path: arg.to_path_buf(),
        source,
    })?;
    if meta.is_dir() {
        first_image_in(arg)
    } else {
        Ok(arg.to_path_buf())
    }
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.starts_with('.'))
        .unwrap_or(false)
}

/// 路径相同（不解析符号链接：同一目录里符号链接和目标是两个"位置"，各翻各的）。
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
}

/// 纯函数：排序一份路径列表（可测）。
pub fn sort_paths(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by(|a, b| natural_path_cmp(a, b));
    paths
}

fn natural_path_cmp(a: &Path, b: &Path) -> Ordering {
    let an = a.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    natural_cmp(an, bn)
}

/// 自然序比较：数字段按数值比，其他段忽略大小写比，最后用原串兜底保证全序。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (0usize, 0usize);
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    while ai < ab.len() && bi < bb.len() {
        let (ac, bc) = (ab[ai], bb[bi]);
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let astart = ai;
            let bstart = bi;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            while bi < bb.len() && bb[bi].is_ascii_digit() {
                bi += 1;
            }
            let anum = &a[astart..ai];
            let bnum = &b[bstart..bi];
            // 去前导 0 再按数值比（长度不同就是数值不同）
            let anum = anum.trim_start_matches('0');
            let bnum = bnum.trim_start_matches('0');
            match anum.len().cmp(&bnum.len()).then_with(|| anum.cmp(bnum)) {
                Ordering::Equal => continue,
                other => return other,
            }
        }
        match ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase()) {
            Ordering::Equal => {
                ai += 1;
                bi += 1;
            }
            other => return other,
        }
    }
    // 一方是另一方的前缀：短的在前
    if ai < ab.len() {
        return Ordering::Greater;
    }
    if bi < bb.len() {
        return Ordering::Less;
    }
    // 自然序相等（`img007` vs `img7`，或只差大小写）：用原串兜底，保证是确定的全序
    a.cmp(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_puts_2_before_10() {
        let names = ["page10.png", "page2.png", "page1.png", "Page3.png"];
        let sorted: Vec<&str> = {
            let mut v = names.to_vec();
            v.sort_by(|a, b| natural_cmp(a, b));
            v
        };
        assert_eq!(
            sorted,
            ["page1.png", "page2.png", "Page3.png", "page10.png"]
        );
    }

    #[test]
    fn natural_order_handles_prefixes_and_padding() {
        assert_eq!(natural_cmp("a", "ab"), Ordering::Less);
        // 数字段相同、补零不同：自然序算相等，靠原串兜底分出先后（必须是确定的全序）
        assert_eq!(natural_cmp("img007.png", "img7.png"), Ordering::Less);
        assert_eq!(natural_cmp("x.png", "x.png"), Ordering::Equal);
        assert_eq!(natural_cmp("IMG_2.JPG", "img_10.JPG"), Ordering::Less);
    }

    #[test]
    fn only_known_extensions_count() {
        assert!(is_image_path(Path::new("/tmp/a.PNG")));
        assert!(is_image_path(Path::new("/tmp/a.avif")));
        assert!(!is_image_path(Path::new("/tmp/a.txt")));
        assert!(!is_image_path(Path::new("/tmp/noext")));
    }

    #[test]
    fn peek_and_step_stop_at_edges() {
        let mut s = Siblings {
            entries: (0..3)
                .map(|i| PathBuf::from(format!("/t/{i}.png")))
                .collect(),
            index: 0,
        };
        assert_eq!(s.peek(-1), None);
        assert_eq!(
            s.step(1).map(|p| p.to_string_lossy().into_owned()),
            Some("/t/1.png".into())
        );
        assert_eq!(s.position_text(), "2 / 3");
        assert!(s.step(1).is_some());
        assert_eq!(s.step(1), None, "最后一张之后要停住");
        assert_eq!(s.index, 2);
    }

    /// 真目录：排序 + 游标 + 不认识的后缀也插进列表。
    #[test]
    fn siblings_of_real_directory() {
        let dir = std::env::temp_dir().join(format!("mojia-nav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建目录");
        for name in ["b10.png", "b2.png", ".hidden.png", "note.txt"] {
            std::fs::write(dir.join(name), b"x").expect("写");
        }
        let odd = dir.join("clipboard-image");
        std::fs::write(&odd, b"x").expect("写");

        let s = siblings_of(&dir.join("b2.png")).expect("列目录");
        let names: Vec<String> = s
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["b2.png", "b10.png"]);
        assert_eq!(s.index, 0);
        assert_eq!(s.position_text(), "1 / 2");

        // 不认识的"文件"也能成为当前图
        let s = siblings_of(&odd).expect("列目录");
        assert!(!s.is_empty());
        assert_eq!(s.current(), Some(odd.as_path()));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn directory_without_images_is_an_error_not_empty_list() {
        let dir = std::env::temp_dir().join(format!("mojia-nav-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建目录");
        std::fs::write(dir.join("a.txt"), b"x").expect("写");
        assert!(matches!(
            first_image_in(&dir),
            Err(NavigateError::NotImage(_))
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}
