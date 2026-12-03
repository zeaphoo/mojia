//! 声音：设备、音量、静音、默认设备。
//!
//! 走 `pactl`（PulseAudio 协议）的 **JSON** 输出：PipeWire 的 `pipewire-pulse`
//! 和真 PulseAudio 都支持，比解析人类可读输出稳得多。没有直接链接 libpulse：
//! 那会引入 C 依赖和线程模型，而我们需要的只是四个操作。
//!
//! 边界（docs/22 §2.4）：这里只做"设备 + 音量 + 静音 + 默认设备"，
//! PipeWire 的节点图/EQ/路由策略不在这里。

use std::process::Command;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sink,
    Source,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sink => "sink",
            Self::Source => "source",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            Self::Sink => "sinks",
            Self::Source => "sources",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// PulseAudio 的 name（不是显示名），用来下发命令
    pub id: String,
    pub description: String,
    /// 0–100
    pub volume: u8,
    pub muted: bool,
    pub is_default: bool,
    /// 监视器（回环）源：默认不在输入列表里展示
    pub is_monitor: bool,
}

impl Device {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.is_default {
            parts.push("默认".to_string());
        }
        parts.push(format!("{}%", self.volume));
        if self.muted {
            parts.push("静音".to_string());
        }
        parts.join(" · ")
    }
}

/// 音频服务在不在（pactl 能连上服务器）。
pub fn available() -> bool {
    matches!(Command::new("pactl").arg("info").output(), Ok(output) if output.status.success())
}

pub fn sinks() -> Vec<Device> {
    list(Kind::Sink)
}

pub fn sources() -> Vec<Device> {
    list(Kind::Source)
}

fn list(kind: Kind) -> Vec<Device> {
    let output = match Command::new("pactl").args(["-f", "json", "list", kind.plural()]).output() {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            tracing::warn!(status = %output.status, "pactl 列设备失败");
            return Vec::new();
        }
        Err(err) => {
            tracing::warn!(%err, "没有 pactl（音频服务未安装？）");
            return Vec::new();
        }
    };

    let json = String::from_utf8_lossy(&output.stdout);
    parse_devices(&json, kind, &default_device(kind))
}

fn default_device(kind: Kind) -> String {
    let key = format!("get-default-{}", kind.as_str());
    Command::new("pactl")
        .arg(key)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default()
}

pub fn set_default(kind: Kind, id: &str) -> Result<(), String> {
    run(&[&format!("set-default-{}", kind.as_str()), id])
}

pub fn set_volume(kind: Kind, id: &str, percent: u8) -> Result<(), String> {
    let value = format!("{}%", percent.min(150));
    run(&[&format!("set-{}-volume", kind.as_str()), id, &value])
}

pub fn set_muted(kind: Kind, id: &str, muted: bool) -> Result<(), String> {
    run(&[&format!("set-{}-mute", kind.as_str()), id, if muted { "1" } else { "0" }])
}

fn run(args: &[&str]) -> Result<(), String> {
    match Command::new("pactl").args(args).output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("pactl {} 失败：{}", args.first().unwrap_or(&""), stderr.trim()))
        }
        Err(err) => Err(format!("执行 pactl 失败：{err}")),
    }
}

// ---- 默认设备（媒体键用）-------------------------------------------------

/// 当前的默认输出设备（声音键改的是它）。
pub fn default_sink() -> Option<Device> {
    sinks().into_iter().find(|device| device.is_default)
}

/// 默认输出设备的音量加/减，返回更新后的设备。
///
/// 音量到 100% 就停住（不搞 GNOME 那种"超过 100% 要确认"的花样）；
/// 静音状态下调音量会先取消静音？**不会**——那是两个独立动作，用户按静音键是另一回事。
pub fn adjust_default_volume(delta: i16) -> Result<Option<Device>, String> {
    let Some(device) = default_sink() else { return Ok(None) };
    let target = next_volume(device.volume, delta);
    if target == device.volume {
        return Ok(Some(device));
    }
    set_volume(Kind::Sink, &device.id, target)?;
    Ok(Some(Device { volume: target, ..device }))
}

/// 默认输出设备静音开关，返回更新后的设备。
pub fn toggle_default_mute() -> Result<Option<Device>, String> {
    let Some(device) = default_sink() else { return Ok(None) };
    let muted = !device.muted;
    set_muted(Kind::Sink, &device.id, muted)?;
    Ok(Some(Device { muted, ..device }))
}

/// 音量步进：夹在 0–100。抽出来是因为"按一下加多少、到头怎么办"必须有测试。
pub fn next_volume(current: u8, delta: i16) -> u8 {
    (i16::from(current) + delta).clamp(0, 100) as u8
}

// ---- 解析（纯函数，好测）-------------------------------------------------

#[derive(Deserialize)]
struct RawDevice {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    volume: Option<serde_json::Value>,
}

/// 解析 `pactl -f json list sinks|sources`。
///
/// 音量在不同设备上可能是 `front-left`、`mono`、`front-left,front-right`……
/// 取第一个声道即可（GNOME 也是这么显示的：单值 + 平衡）。
pub fn parse_devices(json: &str, kind: Kind, default_id: &str) -> Vec<Device> {
    let raw: Vec<RawDevice> = match serde_json::from_str(json) {
        Ok(raw) => raw,
        Err(err) => {
            tracing::warn!(%err, "解析 pactl JSON 失败");
            return Vec::new();
        }
    };

    let mut devices: Vec<Device> = raw
        .into_iter()
        .map(|device| {
            let volume = device
                .volume
                .as_ref()
                .and_then(|volume| volume.as_object())
                .and_then(|channels| channels.values().next())
                .and_then(|channel| channel.get("value_percent"))
                .and_then(|value| value.as_str())
                .and_then(parse_percent)
                .unwrap_or(0);

            Device {
                is_default: device.name == default_id,
                is_monitor: device.name.ends_with(".monitor"),
                description: if device.description.is_empty() {
                    device.name.clone()
                } else {
                    device.description
                },
                id: device.name,
                volume,
                muted: device.mute,
            }
        })
        .collect();

    // 默认设备在前，其余按描述排
    devices.sort_by(|a, b| {
        b.is_default.cmp(&a.is_default).then_with(|| {
            a.description.to_lowercase().cmp(&b.description.to_lowercase())
        })
    });
    let _ = kind; // 目前 sink/source 的解析规则一致；参数留着给将来的差异
    devices
}

/// `"48%"` → 48；`"150%"` → 150（允许放大器那种超 100 的音量，但 UI 里封顶）。
pub fn parse_percent(text: &str) -> Option<u8> {
    let number = text.trim().trim_end_matches('%').trim();
    number.parse::<u16>().ok().map(|value| value.min(150) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = r#"[
      {"index":49,"name":"alsa_output.hdmi","description":"HDA NVidia Digital Stereo (HDMI)",
       "mute":false,"volume":{"front-left":{"value_percent":"48%"},"front-right":{"value_percent":"48%"}}},
      {"index":50,"name":"alsa_output.usb","description":"USB Speakers","mute":true,
       "volume":{"mono":{"value_percent":"100%"}}},
      {"index":51,"name":"alsa_output.monitor","description":"Monitor of X","mute":false,
       "volume":{"front-left":{"value_percent":"0%"}}}
    ]"#;

    #[test]
    fn parses_devices_and_marks_default() {
        let devices = parse_devices(SINKS, Kind::Sink, "alsa_output.usb");
        assert_eq!(devices.len(), 3);
        // 默认设备排最前
        assert_eq!(devices[0].id, "alsa_output.usb");
        assert!(devices[0].is_default);
        assert!(devices[0].muted);
        assert_eq!(devices[0].volume, 100);
        let hdmi = devices.iter().find(|d| d.id == "alsa_output.hdmi").unwrap();
        assert_eq!(hdmi.volume, 48);
        assert!(!hdmi.muted);
        assert!(!hdmi.is_default);
    }

    #[test]
    fn marks_monitor_sources() {
        let devices = parse_devices(SINKS, Kind::Source, "");
        assert!(devices.iter().any(|device| device.is_monitor));
    }

    #[test]
    fn percent_parsing_is_forgiving() {
        assert_eq!(parse_percent("48%"), Some(48));
        assert_eq!(parse_percent(" 100 % "), Some(100));
        assert_eq!(parse_percent("150%"), Some(150));
        assert_eq!(parse_percent("loud"), None);
    }

    #[test]
    fn broken_json_is_not_fatal() {
        assert!(parse_devices("not json", Kind::Sink, "").is_empty());
        assert!(parse_devices("[]", Kind::Sink, "").is_empty());
    }

    #[test]
    fn summary_reads_naturally() {
        let device = Device {
            id: "x".into(),
            description: "Speakers".into(),
            volume: 40,
            muted: false,
            is_default: true,
            is_monitor: false,
        };
        assert_eq!(device.summary(), "默认 · 40%");
        let muted = Device { muted: true, is_default: false, ..device };
        assert_eq!(muted.summary(), "40% · 静音");
    }

    #[test]
    fn volume_steps_clamp_at_both_ends() {
        assert_eq!(next_volume(50, 5), 55);
        assert_eq!(next_volume(98, 5), 100);
        assert_eq!(next_volume(3, -5), 0);
        assert_eq!(next_volume(0, -5), 0, "不能借 i16 绕回 255");
        assert_eq!(next_volume(100, 5), 100);
    }

    #[test]
    fn missing_description_falls_back_to_id() {
        let json = r#"[{"name":"alsa_output.x","mute":false,"volume":{}}]"#;
        let devices = parse_devices(json, Kind::Sink, "");
        assert_eq!(devices[0].description, "alsa_output.x");
        assert_eq!(devices[0].volume, 0);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// 真实会话里的往返（默认 `#[ignore]`：CI/无音频环境不跑）。
    ///
    /// 手动跑：`cargo test -p mojia-audio -- --ignored`
    /// 会把音量改回去，不留副作用。
    #[test]
    #[ignore = "需要真实的 PipeWire/PulseAudio 会话"]
    fn live_volume_roundtrip() {
        if !available() {
            eprintln!("没有音频服务，跳过");
            return;
        }
        let Some(device) = sinks().into_iter().next() else {
            eprintln!("没有输出设备，跳过");
            return;
        };
        let original = device.volume;
        let target = if original > 50 { 20 } else { 80 };

        set_volume(Kind::Sink, &device.id, target).expect("设置音量");
        let after = sinks().into_iter().find(|d| d.id == device.id).expect("设备还在").volume;
        set_volume(Kind::Sink, &device.id, original).expect("恢复音量");

        assert_eq!(after, target, "音量没有写进去");
        eprintln!("音量往返成功：{original}% → {target}% → 已恢复");
    }
}
