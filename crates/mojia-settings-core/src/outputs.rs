//! 每块屏的分辨率 / 方向 / 缩放（多输出设置）。
//!
//! ## 为什么是一个字符串键
//!
//! 每块屏一组配置，键的数量随插着的显示器变化。gsettings 的两种做法：
//!
//! | 做法 | 问题 |
//! |---|---|
//! | 每屏一个 relocatable schema（`/org/mojia/outputs/HDMI-A-1/scale`） | 设置中心的 `KeyDef` 是 `&'static`，路径是运行期拼的 → 搜索/诊断/恢复默认全要跟着改；`gio::Settings` 也要按 (schema, path) 缓存 |
//! | **一个字符串键装整张表**（本文件的选法） | 值不是"人直接写的"，但 `gsettings get` 里一眼能看懂，且所有逻辑都是纯函数，好测 |
//!
//! GNOME 自己也是把每显示器布局放在 `~/.config/monitors.xml`（不是 gsettings），
//! 原因一样：**按显示器动态生成键**在 dconf 里不划算。我们把它收成一行文本。
//!
//! ## 格式
//!
//! ```text
//! *=auto,normal,1.0;HDMI-A-1=1920x1080@60,normal,1.5;DP-1=auto,90,1.0
//! ```
//!
//! - 每项 `连接器名=分辨率,方向,缩放`
//! - `*` 是**所有屏的默认值**（没有单独条目的屏用它）
//! - 分辨率 `auto` = 显示器首选；方向 `normal`/`90`/`180`/`270`
//! - 解析**容错**：坏条目跳过，缺项用默认值补 —— 用户在 `gsettings set` 里手抖
//!   写坏了，不该让整块屏消失

use std::collections::BTreeMap;

/// 所有屏的默认条目（保证表永远非空：空字符串过不了 `ValueType::Str` 的校验）。
///
/// 用 `*` 而不是 `all`：`BTreeMap` 按字典序序列化，`*` 排在所有连接器名前面，
/// 于是 `gsettings get` 里第一眼看到的就是默认值。
pub const FALLBACK: &str = "*";

/// 可用方向（和 `wl_output` 的旋转角一致，用户方向）
pub const TRANSFORMS: &[&str] = &["normal", "90", "180", "270"];

/// 一块屏的配置
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSetting {
    /// `auto` 或 `1920x1080` / `1920x1080@60`
    pub resolution: String,
    /// `normal` / `90` / `180` / `270`
    pub transform: String,
    /// `1.0` / `1.25` / `1.5` / `2.0`
    pub scale: String,
}

impl Default for OutputSetting {
    fn default() -> Self {
        Self {
            resolution: "auto".into(),
            transform: "normal".into(),
            scale: "1.0".into(),
        }
    }
}

impl OutputSetting {
    /// 把不可用的值换成默认值（读坏了不至于让屏黑掉）
    pub fn sanitized(mut self) -> Self {
        if !is_resolution(&self.resolution) {
            self.resolution = "auto".into();
        }
        if !TRANSFORMS.contains(&self.transform.as_str()) {
            self.transform = "normal".into();
        }
        let scale = self.scale.parse::<f64>().unwrap_or(1.0);
        if !(scale.is_finite() && (0.5..=4.0).contains(&scale)) {
            self.scale = "1.0".into();
        } else {
            // 规范成"至少一位小数"：`1.50`/`1.5` 是同一个值，写回时统一成 `1.5`；
            // `2`/`2.0` 统一成 `2.0`（留一位，读的人一眼知道这是小数）
            let mut text = format!("{scale:.2}");
            if text.ends_with('0') {
                text.pop();
            }
            self.scale = text;
        }
        self
    }

    pub fn scale_value(&self) -> f64 {
        self.scale.parse().unwrap_or(1.0)
    }
}

/// `auto` 或 `1920x1080` / `1920x1080@60`
pub fn is_resolution(spec: &str) -> bool {
    let spec = spec.trim();
    if spec.is_empty() || spec == "auto" {
        return spec == "auto";
    }
    let (size, refresh) = match spec.split_once('@') {
        Some((size, refresh)) => (size, Some(refresh)),
        None => (spec, None),
    };
    let Some((width, height)) = size.split_once(['x', 'X']) else {
        return false;
    };
    let ok_int = |text: &str| text.trim().parse::<i32>().map(|v| v > 0).unwrap_or(false);
    if !ok_int(width) || !ok_int(height) {
        return false;
    }
    match refresh {
        Some(refresh) => refresh.trim().parse::<f64>().map(|hz| hz > 0.0).unwrap_or(false),
        None => true,
    }
}

/// 解析整张表（容错）
pub fn parse(spec: &str) -> BTreeMap<String, OutputSetting> {
    let mut map = BTreeMap::new();
    for entry in spec.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((name, rest)) = entry.split_once('=') else { continue };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let mut parts = rest.split(',');
        let resolution = parts.next().unwrap_or("").trim().to_string();
        let transform = parts.next().unwrap_or("").trim().to_string();
        let scale = parts.next().unwrap_or("").trim().to_string();
        let setting = OutputSetting {
            resolution: if resolution.is_empty() { "auto".into() } else { resolution },
            transform: if transform.is_empty() { "normal".into() } else { transform },
            scale: if scale.is_empty() { "1.0".into() } else { scale },
        };
        map.insert(name.to_string(), setting.sanitized());
    }
    if map.is_empty() {
        map.insert(FALLBACK.to_string(), OutputSetting::default());
    }
    map
}

/// 序列化回一行文本（顺序稳定，便于 diff/dconf 里肉眼看）
pub fn serialize(map: &BTreeMap<String, OutputSetting>) -> String {
    map.iter()
        .map(|(name, setting)| {
            format!("{name}={},{},{}", setting.resolution, setting.transform, setting.scale)
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// 连接器名归一化：`mojia-drm-HDMI-A-1` / `HDMI-A-1` / `hdmi-a-1` → `hdmia1`。
///
/// 三个地方对同一块屏的称呼不一样：内核/sysfs 是 `HDMI-A-1`，我们的 `wl_output`
/// 名字是 `mojia-drm-HDMI-A-1`，而 GDK 又原样返回后者。按归一化后的字符串比对，
/// 就不用维持一张"谁叫什么"的映射表（那张表一定会和现实脱节）。
pub fn normalize_connector(name: &str) -> String {
    let name = name.strip_prefix("mojia-drm-").unwrap_or(name);
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// 某块屏最终生效的配置：自己的条目 → `*` → 内置默认
///
/// 名字按 [`normalize_connector`] 比对（`HDMI-A-1` 和 `mojia-drm-HDMI-A-1` 是同一块屏）。
pub fn resolve(map: &BTreeMap<String, OutputSetting>, connector: &str) -> OutputSetting {
    let wanted = normalize_connector(connector);
    map.iter()
        .find(|(name, _)| !is_fallback(name) && normalize_connector(name) == wanted)
        .map(|(_, setting)| setting.clone())
        .or_else(|| map.get(FALLBACK).cloned())
        .unwrap_or_default()
        .sanitized()
}

fn is_fallback(name: &str) -> bool {
    name == FALLBACK
}

/// 改一块屏的配置，保留其它屏的条目
pub fn update(
    map: &BTreeMap<String, OutputSetting>,
    connector: &str,
    setting: OutputSetting,
) -> BTreeMap<String, OutputSetting> {
    let mut next = map.clone();
    // 同一块屏可能已经有一条"另一种写法"的旧条目（`HDMI-A-1` vs
    // `mojia-drm-HDMI-A-1`）：先清掉，避免表里堆两份互相打架
    let wanted = normalize_connector(connector);
    next.retain(|name, _| is_fallback(name) || normalize_connector(name) != wanted);
    next.insert(connector.to_string(), setting.sanitized());
    if !next.contains_key(FALLBACK) {
        next.insert(FALLBACK.to_string(), OutputSetting::default());
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_every_monitor() {
        let spec = "*=auto,normal,1.0;DP-1=auto,90,1.0;HDMI-A-1=1920x1080@60,normal,1.5";
        let map = parse(spec);
        assert_eq!(map.len(), 3);
        // 序列化顺序 = 字典序（`*` 最先），所以写法要和上面一致
        assert_eq!(serialize(&map), spec);
        // 再解析一遍必须完全一样（写回 dconf 时不会来回抖动）
        assert_eq!(parse(&serialize(&map)), map);
    }

    #[test]
    fn parse_is_forgiving() {
        // 坏条目跳过、缺项补默认、空串也能用
        let map = parse(";;HDMI-A-1=2560x1440;;garbage;DP-1");
        assert_eq!(map.len(), 1);
        assert_eq!(map["HDMI-A-1"].resolution, "2560x1440");
        assert_eq!(map["HDMI-A-1"].transform, "normal");
        assert_eq!(map["HDMI-A-1"].scale, "1.0");

        let empty = parse("");
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[FALLBACK], OutputSetting::default());
    }

    #[test]
    fn invalid_values_fall_back() {
        let map = parse("HDMI-A-1=999x,upside-down,0.1");
        let setting = &map["HDMI-A-1"];
        assert_eq!(setting.resolution, "auto", "不认识的模式不该被当成有效值");
        assert_eq!(setting.transform, "normal");
        assert_eq!(setting.scale, "1.0", "0.1 倍缩放等于看不见，退回 1.0");
    }

    #[test]
    fn resolve_uses_fallback_then_default() {
        let map = parse("*=1280x720,180,1.25");
        // 没单独条目 → 用 all
        assert_eq!(resolve(&map, "HDMI-A-1").resolution, "1280x720");
        assert_eq!(resolve(&map, "HDMI-A-1").transform, "180");
        // 连 `*` 都没有 → 内置默认
        let map = BTreeMap::new();
        assert_eq!(resolve(&map, "HDMI-A-1"), OutputSetting::default());
    }

    #[test]
    fn update_preserves_other_entries() {
        let map = parse("*=auto,normal,1.0;DP-1=auto,90,1.0");
        let next = update(
            &map,
            "HDMI-A-1",
            OutputSetting {
                resolution: "3840x2160@60".into(),
                transform: "normal".into(),
                scale: "2.0".into(),
            },
        );
        assert_eq!(next.len(), 3);
        assert_eq!(next["DP-1"].transform, "90");
        assert_eq!(next["HDMI-A-1"].resolution, "3840x2160@60");
    }

    #[test]
    fn update_never_leaves_table_empty() {
        let next = update(&BTreeMap::new(), "DP-1", OutputSetting::default());
        assert!(next.contains_key(FALLBACK));
        assert!(serialize(&next).contains("DP-1="));
    }

    #[test]
    fn connector_names_from_different_sources_resolve_to_one_entry() {
        // 设置中心写的是 sysfs 名字，Shell 拿到的是 wl_output 名字
        let map = parse("*=auto,normal,1.0;HDMI-A-1=1920x1080@60,normal,1.5");
        for spelling in ["HDMI-A-1", "mojia-drm-HDMI-A-1", "hdmi-a-1"] {
            let setting = resolve(&map, spelling);
            assert_eq!(setting.resolution, "1920x1080@60", "{spelling} 应该命中同一块屏");
            assert_eq!(setting.scale, "1.5");
        }
        // 另一块屏仍然拿到 `*`
        assert_eq!(resolve(&map, "DP-1").resolution, "auto");
    }

    #[test]
    fn update_replaces_stale_spelling() {
        let map = parse("*=auto,normal,1.0;HDMI-A-1=auto,normal,1.0");
        let next = update(
            &map,
            "mojia-drm-HDMI-A-1",
            OutputSetting { scale: "2.0".into(), ..OutputSetting::default() },
        );
        // 表里只剩一份（`*` + 新条目），不会两种写法各一条
        assert_eq!(next.len(), 2);
        assert_eq!(resolve(&next, "HDMI-A-1").scale, "2.0");
    }

    #[test]
    fn resolution_spec_validation() {
        for good in ["auto", "1920x1080", "3840x2160@60", "1280x720@59.94"] {
            assert!(is_resolution(good), "{good} 应该是合法模式");
        }
        for bad in ["", "1920", "abcxdef", "0x0", "1920x1080@fast", "1920x-1"] {
            assert!(!is_resolution(bad), "{bad} 不该被当成合法模式");
        }
    }

    #[test]
    fn scale_is_normalized() {
        let setting = OutputSetting { scale: "1.50".into(), ..OutputSetting::default() }.sanitized();
        assert_eq!(setting.scale, "1.5");
        let setting = OutputSetting { scale: "2".into(), ..OutputSetting::default() }.sanitized();
        assert_eq!(setting.scale, "2.0");
        // 2 和 2.0 都要能读回成同一个数
        assert!((setting.scale_value() - 2.0).abs() < 1e-9);
    }
}
