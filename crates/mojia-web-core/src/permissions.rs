//! 站点权限：**默认拒绝**，用户点了"记住"才落盘。
//!
//! 数据形状是 `origin → 允许的种类列表`（只记"允许"，不记"拒绝"：
//! 拒绝是默认值，写下来只会让文件越滚越大）。
//!
//! 这一层只管策略与持久化；真正弹不弹窗、弹什么，是 UI 的事。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::atomic;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionKind {
    Geolocation,
    Notifications,
    Microphone,
    Camera,
    ClipboardRead,
    PointerLock,
    Other,
}

impl PermissionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Geolocation => "读取你的位置",
            Self::Notifications => "给你发通知",
            Self::Microphone => "使用麦克风",
            Self::Camera => "使用摄像头",
            Self::ClipboardRead => "读取剪贴板",
            Self::PointerLock => "锁定鼠标指针",
            Self::Other => "使用一项浏览器能力",
        }
    }

    pub fn all() -> [Self; 7] {
        [
            Self::Geolocation,
            Self::Notifications,
            Self::Microphone,
            Self::Camera,
            Self::ClipboardRead,
            Self::PointerLock,
            Self::Other,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SitePermissions {
    pub origin: String,
    #[serde(default)]
    pub allowed: Vec<PermissionKind>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub sites: Vec<SitePermissions>,
}

impl Permissions {
    pub fn new() -> Self {
        Self::default()
    }

    /// **默认拒绝**：没记过就是 `false`
    pub fn is_allowed(&self, origin: &str, kind: PermissionKind) -> bool {
        self.sites
            .iter()
            .find(|site| site.origin == origin)
            .map(|site| site.allowed.contains(&kind))
            .unwrap_or(false)
    }

    pub fn allow(&mut self, origin: &str, kind: PermissionKind) {
        if origin.is_empty() {
            return;
        }
        match self.sites.iter_mut().find(|site| site.origin == origin) {
            Some(site) => {
                if !site.allowed.contains(&kind) {
                    site.allowed.push(kind);
                }
            }
            None => self.sites.push(SitePermissions {
                origin: origin.to_string(),
                allowed: vec![kind],
            }),
        }
    }

    pub fn deny(&mut self, origin: &str, kind: PermissionKind) {
        if let Some(site) = self.sites.iter_mut().find(|site| site.origin == origin) {
            site.allowed.retain(|allowed| *allowed != kind);
            if site.allowed.is_empty() {
                self.sites.retain(|site| site.origin != origin);
            }
        }
    }

    pub fn forget_site(&mut self, origin: &str) {
        self.sites.retain(|site| site.origin != origin);
    }

    pub fn len(&self) -> usize {
        self.sites.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        atomic::write_atomic_str(path, &format!("{json}\n"))
    }
}

/// `https://a.b/c?d=1` → `https://a.b`（权限按 origin 记，不按页面）
pub fn origin_of(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.is_empty() {
        return None;
    }
    // 去掉 userinfo（`user:pass@host`）
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.to_ascii_lowercase();
    Some(format!("{scheme}://{host}"))
}

/// UI 上显示的站点名（`https://a.b:8443` → `a.b:8443`）
pub fn site_label(origin: &str) -> String {
    origin
        .split_once("://")
        .map(|(_, rest)| rest.to_string())
        .unwrap_or_else(|| origin.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_deny() {
        let permissions = Permissions::new();
        assert!(!permissions.is_allowed("https://a.b", PermissionKind::Camera));
    }

    #[test]
    fn allow_and_deny_by_origin() {
        let mut permissions = Permissions::new();
        permissions.allow("https://a.b", PermissionKind::Camera);
        assert!(permissions.is_allowed("https://a.b", PermissionKind::Camera));
        assert!(!permissions.is_allowed("https://c.d", PermissionKind::Camera));
        assert!(!permissions.is_allowed("https://a.b", PermissionKind::Microphone));

        permissions.deny("https://a.b", PermissionKind::Camera);
        assert!(!permissions.is_allowed("https://a.b", PermissionKind::Camera));
        assert!(permissions.is_empty(), "只剩空的站点条目时要清掉");
    }

    #[test]
    fn forget_site_removes_everything() {
        let mut permissions = Permissions::new();
        permissions.allow("https://a.b", PermissionKind::Camera);
        permissions.allow("https://a.b", PermissionKind::Notifications);
        permissions.forget_site("https://a.b");
        assert!(permissions.is_empty());
    }

    #[test]
    fn origin_normalization() {
        assert_eq!(
            origin_of("https://A.B:8443/x?y#z").as_deref(),
            Some("https://a.b:8443")
        );
        assert_eq!(origin_of("http://user:pw@a.b/").as_deref(), Some("http://a.b"));
        assert_eq!(origin_of("file:///tmp/x"), None);
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("mojia://start"), None);
    }

    #[test]
    fn site_label_strips_scheme() {
        assert_eq!(site_label("https://a.b:8443"), "a.b:8443");
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "mojia-web-perms-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("permissions.json");
        let mut permissions = Permissions::new();
        permissions.allow("https://a.b", PermissionKind::Microphone);
        permissions.save(&path).unwrap();
        assert_eq!(Permissions::load(&path), permissions);
        // 坏文件 → 空（默认拒绝），不挡启动
        std::fs::write(&path, "{oops").unwrap();
        assert!(Permissions::load(&path).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn kinds_have_labels() {
        for kind in PermissionKind::all() {
            assert!(!kind.label().is_empty());
        }
    }
}
