//! 输入法**框架**：原生引擎注册表 + 启用清单。
//!
//! 边界（docs/22 §2.4）：这里只管"系统里有哪些输入法、启用哪些、顺序"，
//! **不管**某个输入法的内部偏好（候选数、模糊音、词库）——那些是引擎自己的
//! 首选项程序（`setup` 字段指向它）。
//!
//! 三处共用：会话按清单拉起前端、设置中心显示/启停、Shell（将来做指示器）。

/// 一个原生引擎（能跑在 Mojia 的 `text-input-v3` + `input-method-v2` 上）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeEngine {
    /// gsettings `enabled-engines` 里存的值，也是 IBus 的 engine name
    pub id: &'static str,
    /// 会话要拉起的前端可执行文件
    pub binary: &'static str,
    /// 引擎自己的首选项程序（`None` = 没有首选项）
    pub setup: Option<&'static str>,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub subtitle_zh: &'static str,
    pub subtitle_en: &'static str,
}

pub const NATIVE_ENGINES: &[NativeEngine] = &[NativeEngine {
    id: "mojia",
    binary: "mojia-ime-wayland",
    setup: Some("mojia-ime-settings"),
    title_zh: "墨家输入法",
    title_en: "Mojia IME",
    subtitle_zh: "拼音；原生 Wayland（text-input-v3 + input-method-v2），不依赖 ibus-daemon",
    subtitle_en: "Pinyin over native Wayland (text-input-v3 + input-method-v2), no ibus-daemon",
}];

pub fn engine(id: &str) -> Option<&'static NativeEngine> {
    NATIVE_ENGINES.iter().find(|engine| engine.id == id)
}

pub fn is_enabled(enabled: &[String], id: &str) -> bool {
    enabled.iter().any(|candidate| candidate == id)
}

/// 清洗启用清单：去空白、只留认识的 ID、去重、保持顺序。
///
/// 丢掉不认识的 ID 是**故意**的：会话拉不起它们，写进 dconf 只会让用户以为启用了。
pub fn normalize_enabled(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in raw {
        let id = id.trim();
        if id.is_empty() || engine(id).is_none() || out.iter().any(|seen| seen == id) {
            continue;
        }
        out.push(id.to_string());
    }
    out
}

/// 打开/关闭一个引擎，保持其余项的顺序。
pub fn toggle(enabled: &[String], id: &str, on: bool) -> Vec<String> {
    let mut out = normalize_enabled(enabled);
    let present = out.iter().any(|candidate| candidate == id);
    if on && !present && engine(id).is_some() {
        out.push(id.to_string());
    } else if !on && present {
        out.retain(|candidate| candidate != id);
    }
    out
}

/// 会话要拉起的引擎（按清单顺序）。
pub fn launch_plan(enabled: &[String]) -> Vec<&'static NativeEngine> {
    normalize_enabled(enabled).iter().filter_map(|id| engine(id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn registry_is_consistent() {
        for engine in NATIVE_ENGINES {
            assert!(!engine.id.is_empty());
            assert!(!engine.binary.is_empty());
            assert!(engine.setup.is_some(), "{} 没有首选项程序", engine.id);
            assert!(!engine.title_zh.is_empty() && !engine.title_en.is_empty());
            assert!(!engine.subtitle_zh.is_empty() && !engine.subtitle_en.is_empty());
        }
    }

    #[test]
    fn normalize_drops_unknown_and_duplicates() {
        let raw = list(&["mojia", "ibus-libpinyin", " mojia ", "", "mojia"]);
        assert_eq!(normalize_enabled(&raw), vec!["mojia"]);
    }

    #[test]
    fn toggle_keeps_order_and_ignores_unknown() {
        let enabled = list(&["mojia"]);
        assert!(toggle(&enabled, "mojia", false).is_empty());
        assert_eq!(toggle(&enabled, "mojia", true), vec!["mojia"]);
        assert_eq!(toggle(&[], "unknown", true), Vec::<String>::new());
        // 关闭一个没启用的引擎：什么都不变
        assert_eq!(toggle(&enabled, "mojia", false), Vec::<String>::new());
    }

    #[test]
    fn launch_plan_follows_enabled_order() {
        let plan: Vec<&str> = launch_plan(&list(&["mojia"])).iter().map(|e| e.binary).collect();
        assert_eq!(plan, vec!["mojia-ime-wayland"]);
        assert!(launch_plan(&[]).is_empty(), "空清单 = 用户关掉了输入法");
        assert!(launch_plan(&list(&["ibus-rime"])).is_empty(), "外部引擎不在原生计划里");
    }
}
