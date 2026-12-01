//! 侧栏位置（Places）。
//!
//! XDG 目录名是**本地化**的：本机就是"桌面 / 下载 / 文档 / 音乐 / 图片 / 视频"。
//! 所以一律走 `g_get_user_special_dir`，不硬编码英文名（也不拼 `$HOME/Desktop`）。

use std::path::Path;

use crate::location::Location;

/// 侧栏里一栏的位置。
#[derive(Debug, Clone)]
pub struct Place {
    /// 显示文字。
    pub label: String,
    /// 去哪。
    pub location: Location,
    /// 图标名（freedesktop 主题里的名字）。
    pub icon: String,
}

impl Place {
    fn new(label: &str, location: Location, icon: &str) -> Self {
        Self {
            label: label.to_string(),
            location,
            icon: icon.to_string(),
        }
    }
}

/// 主位置：主目录 + 各个 XDG 目录（存在才列），最后是文件系统与回收站。
pub fn places() -> Vec<Place> {
    let mut places = Vec::new();
    places.push(Place::new("主目录", Location::home(), "user-home"));

    let special = [
        ("桌面", glib::UserDirectory::Desktop, "user-desktop"),
        ("文档", glib::UserDirectory::Documents, "folder-documents"),
        ("下载", glib::UserDirectory::Downloads, "folder-download"),
        ("音乐", glib::UserDirectory::Music, "folder-music"),
        ("图片", glib::UserDirectory::Pictures, "folder-pictures"),
        ("视频", glib::UserDirectory::Videos, "folder-videos"),
    ];
    for (label, directory, icon) in special {
        let Some(path) = glib::user_special_dir(directory) else {
            continue;
        };
        // 没有这个文件夹（或被指到主目录本身）就不列，免得侧栏出现一堆重复项。
        if !path.is_dir() || path == glib::home_dir() {
            continue;
        }
        places.push(Place::new(label, Location::for_path(&path), icon));
    }

    if !places.iter().any(|place| place.location.is_root()) {
        places.push(Place::new(
            "文件系统",
            Location::for_path(Path::new("/")),
            "drive-harddisk",
        ));
    }
    if let Ok(trash) = Location::parse("trash:///") {
        places.push(Place::new("回收站", trash, "user-trash"));
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_start_at_home_and_end_with_trash() {
        let places = places();
        assert!(!places.is_empty());
        assert_eq!(places[0].label, "主目录");
        assert_eq!(
            places.last().map(|place| place.label.as_str()),
            Some("回收站")
        );
    }

    #[test]
    fn every_place_has_a_uri_and_an_icon() {
        for place in places() {
            assert!(
                place.location.uri().starts_with("file://")
                    || place.location.uri().starts_with("trash:")
            );
            assert!(!place.icon.is_empty(), "{} 没有图标名", place.label);
        }
    }

    #[test]
    fn nothing_is_listed_twice() {
        let places = places();
        for (index, place) in places.iter().enumerate() {
            for other in &places[index + 1..] {
                assert_ne!(
                    place.location.uri(),
                    other.location.uri(),
                    "重复位置：{}",
                    place.label
                );
            }
        }
    }
}
