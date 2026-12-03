//! 会话文件读写：**原子写 + 坏文件隔离**。
//!
//! 规则（docs/21 §6）：
//!
//! - 写：先写 `session.json.tmp` → `fsync` → `rename` 覆盖。断电最坏情况是"旧的完整体"，
//!   绝不会出现半个 JSON；
//! - 读：`Missing` 不算错误（第一次启动）；`Parse` / `Invalid` 都算"坏了" → 调用方把文件
//!   改名成 `session.json.bad`，再开空白会话。**绝不静默丢**。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::session::SessionSnapshot;

#[derive(Debug)]
pub enum LoadError {
    /// 文件不存在：第一次启动，不是错误
    Missing,
    Io(io::Error),
    /// JSON 结构不合法
    Parse(String),
    /// 结构合法但内容不合法（空窗口、下标越界、空 URL…）
    Invalid(Vec<String>),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "没有会话文件"),
            Self::Io(err) => write!(f, "读会话文件失败：{err}"),
            Self::Parse(err) => write!(f, "会话文件不是合法 JSON：{err}"),
            Self::Invalid(errors) => write!(f, "会话内容不合法：{}", errors.join("；")),
        }
    }
}

pub fn save(path: &Path, snapshot: &SessionSnapshot) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = tmp_path(path);
    let json = serde_json::to_vec_pretty(snapshot)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.write_all(b"\n")?;
        // 落盘再 rename：否则断电时 rename 成功、内容还是空的
        file.sync_all()?;
    }

    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load(path: &Path) -> Result<SessionSnapshot, LoadError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(LoadError::Missing),
        Err(err) => return Err(LoadError::Io(err)),
    };
    let snapshot: SessionSnapshot =
        serde_json::from_str(&text).map_err(|err| LoadError::Parse(err.to_string()))?;
    snapshot
        .validate()
        .map_err(LoadError::Invalid)
        .map(|()| snapshot)
}

/// 把坏掉的会话文件改名成 `session.json.bad`（同一个位置，方便用户手动捞回来）
pub fn quarantine(path: &Path) -> Option<PathBuf> {
    if !path.exists() {
        return None;
    }
    let bad = path.with_extension("json.bad");
    // 已经有一份旧的 .bad 就先加时间戳，别覆盖用户上次的现场
    let bad = if bad.exists() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        path.with_extension(format!("json.bad.{stamp}"))
    } else {
        bad
    };
    fs::rename(path, &bad).ok().map(|()| bad)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::WindowSnapshot;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-session-{}-{tag}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample() -> SessionSnapshot {
        SessionSnapshot {
            windows: vec![
                WindowSnapshot {
                    tabs: vec![
                        crate::session::TabSnapshot {
                            url: "https://a.b/".into(),
                            title: "A".into(),
                        },
                        crate::session::TabSnapshot {
                            url: "mojia://start".into(),
                            title: "起始页".into(),
                        },
                    ],
                    active: 1,
                    groups: Vec::new(),
                    split: None,
                },
                WindowSnapshot {
                    tabs: vec![crate::session::TabSnapshot {
                        url: "https://c.d/".into(),
                        title: String::new(),
                    }],
                    active: 0,
                    groups: Vec::new(),
                    split: None,
                },
            ],
            active: 1,
        }
    }

    #[test]
    fn roundtrip_and_no_tmp_left_behind() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("session.json");
        let snapshot = sample();
        save(&path, &snapshot).unwrap();
        assert_eq!(load(&path).unwrap(), snapshot);
        assert!(!dir.join("session.json.tmp").exists(), "临时文件没清掉");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_is_not_an_error_state() {
        let dir = temp_dir("missing");
        assert!(matches!(
            load(&dir.join("session.json")),
            Err(LoadError::Missing)
        ));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn garbage_json_is_reported_and_quarantined() {
        let dir = temp_dir("garbage");
        let path = dir.join("session.json");
        fs::write(&path, "{not json").unwrap();
        assert!(matches!(load(&path), Err(LoadError::Parse(_))));
        let bad = quarantine(&path).expect("应该被改名");
        assert!(bad.exists());
        assert!(!path.exists());
        assert!(bad.to_string_lossy().contains(".bad"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_content_is_reported() {
        let dir = temp_dir("invalid");
        let path = dir.join("session.json");
        fs::write(&path, r#"{"windows":[{"tabs":[],"active":0}]}"#).unwrap();
        match load(&path) {
            Err(LoadError::Invalid(errors)) => assert!(!errors.is_empty()),
            other => panic!("应该是 Invalid，实际 {other:?}"),
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn quarantine_keeps_previous_bad_file() {
        let dir = temp_dir("twice");
        let path = dir.join("session.json");
        fs::write(&path, "x").unwrap();
        let first = quarantine(&path).unwrap();
        fs::write(&path, "y").unwrap();
        let second = quarantine(&path).unwrap();
        assert_ne!(first, second);
        assert!(first.exists() && second.exists());
        fs::remove_dir_all(&dir).ok();
    }
}
