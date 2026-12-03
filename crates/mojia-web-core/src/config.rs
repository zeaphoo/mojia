//! 配置（`~/.config/mojia/web/config.toml`）。
//!
//! W6 只放两件真用得上的事：**下载前是否询问保存位置**、**下载目录**。
//! 其它东西（键位覆盖、主题、侧栏位置）等真要做的时候再往里加 ——
//! 一个空着的"万能配置 struct"比没有配置更糟。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::Paths;

pub const COMMENTED_TEMPLATE: &str = r#"# mojia-web 的配置（删掉注释即可生效；改完重开浏览器）
#
# 下载：
#   ask = true  → 每次下载都先问「另存为…」（默认 false，直接落到 dir）
#   dir = "…"   → 下载目录（默认 ~/Downloads）
#
# 内存：
#   max_live_tabs = 0 → 不限制（默认 8）；超过就把"最久没看、且不是固定/没在放声音/不在分屏"
#   的标签休眠：页面释放、点回去重新加载
#
# [downloads]
# ask = false
# dir = "~/Downloads"
#
# [memory]
# max_live_tabs = 8
"#;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub downloads: DownloadPrefs,
    #[serde(default)]
    pub memory: MemoryPrefs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPrefs {
    /// 同时存活的标签上限（0 = 不限制）
    #[serde(default = "default_max_live_tabs")]
    pub max_live_tabs: usize,
}

fn default_max_live_tabs() -> usize {
    8
}

impl Default for MemoryPrefs {
    fn default() -> Self {
        Self {
            max_live_tabs: default_max_live_tabs(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadPrefs {
    /// 每次下载前问"另存为…"
    #[serde(default)]
    pub ask: bool,
    /// 下载目录；空 = `~/Downloads`
    #[serde(default)]
    pub dir: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// 文件不存在时写一份带注释的模板（不覆盖用户的文件）
    pub fn ensure_template(path: &Path) {
        if path.exists() {
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, COMMENTED_TEMPLATE);
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        crate::atomic::write_atomic_str(path, &text)
    }

    pub fn load_default(paths: &Paths) -> Self {
        let path = paths.config_file();
        Self::ensure_template(&path);
        Self::load(&path)
    }

    /// 下载目录：配置优先，其次 `~/Downloads`，最后 `/tmp`
    pub fn download_dir(&self) -> PathBuf {
        if let Some(dir) = self.downloads.dir.as_deref().filter(|dir| !dir.trim().is_empty()) {
            if let Some(rest) = dir.strip_prefix("~/") {
                if let Some(home) = crate::paths::home_dir() {
                    return home.join(rest);
                }
            }
            return PathBuf::from(dir);
        }
        crate::paths::home_dir()
            .map(|home| home.join("Downloads"))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths::from_env(|key| (key == "MOJIA_WEB_HOME").then(|| "/s".to_string()))
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-config-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_ask_off_and_home_downloads() {
        let config = Config::default();
        assert!(!config.downloads.ask);
        assert!(config.download_dir().ends_with("Downloads"));
    }

    #[test]
    fn memory_default_and_parse() {
        let config = Config::default();
        assert_eq!(config.memory.max_live_tabs, 8);
        let parsed: Config = toml::from_str("[memory]\nmax_live_tabs = 0\n").unwrap();
        assert_eq!(parsed.memory.max_live_tabs, 0);
        let parsed: Config = toml::from_str("").unwrap();
        assert_eq!(parsed.memory.max_live_tabs, 8);
    }

    #[test]
    fn parses_toml_and_roundtrips() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("config.toml");
        let config = Config {
            downloads: DownloadPrefs {
                ask: true,
                dir: Some("/data/dl".into()),
            },
            ..Config::default()
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        assert_eq!(Config::load(&path).download_dir(), PathBuf::from("/data/dl"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_or_bad_file_falls_back_to_defaults() {
        let dir = temp_dir("bad");
        let path = dir.join("config.toml");
        assert_eq!(Config::load(&path), Config::default());
        std::fs::write(&path, "not = [valid").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_is_written_once() {
        let dir = temp_dir("template");
        let path = dir.join("config.toml");
        Config::ensure_template(&path);
        assert!(std::fs::read_to_string(&path).unwrap().contains("[downloads]"));
        std::fs::write(&path, "[downloads]\nask = true\n").unwrap();
        Config::ensure_template(&path);
        assert!(Config::load(&path).downloads.ask, "不能覆盖已有配置");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tilde_dir_expands() {
        let config = Config {
            downloads: DownloadPrefs {
                ask: false,
                dir: Some("~/下载".into()),
            },
            ..Config::default()
        };
        let resolved = config.download_dir();
        assert!(resolved.ends_with("下载"));
        assert!(!resolved.to_string_lossy().starts_with('~'));
    }

    #[test]
    fn load_default_writes_template_into_temp_home() {
        let dir = temp_dir("load-default");
        let paths = Paths::from_env({
            let dir = dir.clone();
            move |key| (key == "MOJIA_WEB_HOME").then(|| dir.to_string_lossy().to_string())
        });
        let config = Config::load_default(&paths);
        assert!(!config.downloads.ask);
        let file = paths.config_file();
        assert!(file.exists(), "应该写出模板：{}", file.display());
        assert!(std::fs::read_to_string(&file).unwrap().contains("[downloads]"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
