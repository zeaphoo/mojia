//! XDG 路径。
//!
//! 所有路径都能被 `MOJIA_WEB_HOME` 整体重定向（测试/沙箱用），规则：
//!
//! | 内容 | 默认 |
//! |---|---|
//! | 配置 | `$XDG_CONFIG_HOME/mojia/web`（缺省 `~/.config/mojia/web`） |
//! | 状态（会话） | `$XDG_STATE_HOME/mojia/web`（缺省 `~/.local/state/mojia/web`） |
//! | 数据（书签/历史/笔记） | `$XDG_DATA_HOME/mojia/web`（缺省 `~/.local/share/mojia/web`） |
//! | 缓存（WebKit profile 目录） | `$XDG_CACHE_HOME/mojia/web`（缺省 `~/.cache/mojia/web`） |

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    pub fn resolve() -> Self {
        Self::from_env(|key| std::env::var(key).ok())
    }

    /// 便于测试：环境变量从一个闭包里取
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(home) = get("MOJIA_WEB_HOME") {
            let base = PathBuf::from(home);
            return Self {
                config: base.join("config"),
                state: base.join("state"),
                data: base.join("data"),
                cache: base.join("cache"),
            };
        }

        let home = get("HOME").map(PathBuf::from).unwrap_or_default();
        let xdg = |key: &str, fallback: &str| -> PathBuf {
            match get(key) {
                Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("mojia/web"),
                _ => home.join(fallback).join("mojia/web"),
            }
        };

        Self {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            state: xdg("XDG_STATE_HOME", ".local/state"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            cache: xdg("XDG_CACHE_HOME", ".cache"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    pub fn session_file(&self) -> PathBuf {
        self.state.join("session.json")
    }

    pub fn bookmarks_file(&self) -> PathBuf {
        self.data.join("bookmarks.json")
    }

    pub fn history_db(&self) -> PathBuf {
        self.data.join("history.sqlite")
    }

    pub fn downloads_file(&self) -> PathBuf {
        self.data.join("downloads.json")
    }

    pub fn permissions_file(&self) -> PathBuf {
        self.data.join("permissions.json")
    }

    pub fn notes_dir(&self) -> PathBuf {
        self.data.join("notes")
    }

    /// WebKit 的 profile 目录（data / cache 两个都要给它）
    pub fn profile_dirs(&self, profile: &str) -> (PathBuf, PathBuf) {
        (
            self.data.join("profiles").join(profile),
            self.cache.join("profiles").join(profile),
        )
    }

    /// 起始页/内部页用（`file://` 场景）
    pub fn internal_dir(&self) -> PathBuf {
        self.data.join("internal")
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [&self.config, &self.state, &self.data, &self.cache] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// `$HOME` 的便捷取法（`omnibox` 里的 `~/` 展开用）
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// 把 `~/x` 展开成绝对路径（不碰文件系统，纯字符串）
pub fn expand_tilde(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let owned: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| {
            owned
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        }
    }

    #[test]
    fn xdg_defaults() {
        let paths = Paths::from_env(env(&[("HOME", "/home/mo")]));
        assert_eq!(paths.config, PathBuf::from("/home/mo/.config/mojia/web"));
        assert_eq!(
            paths.state,
            PathBuf::from("/home/mo/.local/state/mojia/web")
        );
        assert_eq!(
            paths.data,
            PathBuf::from("/home/mo/.local/share/mojia/web")
        );
        assert_eq!(paths.cache, PathBuf::from("/home/mo/.cache/mojia/web"));
    }

    #[test]
    fn xdg_overrides() {
        let paths = Paths::from_env(env(&[
            ("HOME", "/home/mo"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_STATE_HOME", "/st"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CACHE_HOME", "/cache"),
        ]));
        assert_eq!(paths.config, PathBuf::from("/cfg/mojia/web"));
        assert_eq!(paths.state, PathBuf::from("/st/mojia/web"));
        assert_eq!(paths.data, PathBuf::from("/data/mojia/web"));
        assert_eq!(paths.cache, PathBuf::from("/cache/mojia/web"));
    }

    #[test]
    fn mojia_web_home_wins() {
        let paths = Paths::from_env(env(&[
            ("HOME", "/home/mo"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("MOJIA_WEB_HOME", "/tmp/sandbox"),
        ]));
        assert_eq!(paths.config, PathBuf::from("/tmp/sandbox/config"));
        assert_eq!(paths.session_file(), PathBuf::from("/tmp/sandbox/state/session.json"));
        assert_eq!(paths.history_db(), PathBuf::from("/tmp/sandbox/data/history.sqlite"));
    }

    #[test]
    fn data_files_share_the_data_dir() {
        let paths = Paths::from_env(env(&[("MOJIA_WEB_HOME", "/s")]));
        assert_eq!(paths.bookmarks_file(), PathBuf::from("/s/data/bookmarks.json"));
        assert_eq!(paths.downloads_file(), PathBuf::from("/s/data/downloads.json"));
        assert_eq!(
            paths.permissions_file(),
            PathBuf::from("/s/data/permissions.json")
        );
        assert_eq!(paths.history_db(), PathBuf::from("/s/data/history.sqlite"));
        assert_eq!(paths.notes_dir(), PathBuf::from("/s/data/notes"));
    }

    #[test]
    fn profile_dirs_split_data_and_cache() {
        let paths = Paths::from_env(env(&[("MOJIA_WEB_HOME", "/s")]));
        let (data, cache) = paths.profile_dirs("default");
        assert_eq!(data, PathBuf::from("/s/data/profiles/default"));
        assert_eq!(cache, PathBuf::from("/s/cache/profiles/default"));
    }

    #[test]
    fn expand_tilde_only_for_prefix() {
        assert_eq!(expand_tilde(Path::new("a/~/b")), PathBuf::from("a/~/b"));
        assert_eq!(expand_tilde(Path::new("/abs/x")), PathBuf::from("/abs/x"));
    }
}
