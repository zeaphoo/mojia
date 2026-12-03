//! 网络：设备、IPv4、Wi-Fi。
//!
//! 走 `nmcli -t`（terse 输出）：PipeWire 那边用 `pactl`、gsettings 那边用 CLI，
//! 这里保持同一个取舍——**不直接连 NetworkManager 的 D-Bus**。
//! 理由：真正的难点是 secret agent（要连密码弹窗）和 polkit，而 `nmcli` 已经把
//! 这两条路走通了；我们只需要解析它稳定的 terse 格式。
//!
//! 边界（docs/22 §2.4）：这里管"连哪个网、开关 Wi-Fi、看 IP"，
//! 不碰 NetworkManager 的 profile 细节（路由表、绑定、VPN 插件）。

use std::process::Command;

use tracing::warn;

// ---- 通用状态 ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct General {
    /// `connected` / `disconnected` / `connecting` / `unavailable`…
    pub state: String,
    pub wifi_enabled: bool,
    /// 无线硬件是否存在（false 时界面上不显示 Wi-Fi 开关）
    pub wifi_hardware: bool,
}

impl General {
    pub fn state_zh(&self) -> &'static str {
        match self.state.as_str() {
            "connected" => "已连接",
            "connected (local only)" => "仅本地",
            "connected (site only)" => "仅站点",
            "connecting" => "正在连接",
            "disconnecting" => "正在断开",
            "disconnected" => "未连接",
            "asleep" => "休眠",
            _ => "未知",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// `ethernet` / `wifi` / `wwan` / `bluetooth` …
    pub kind: String,
    /// `connected` / `disconnected` / `unavailable` / `unmanaged` …
    pub state: String,
    pub connection: String,
}

impl Device {
    pub fn kind_zh(&self) -> &'static str {
        match self.kind.as_str() {
            "ethernet" => "有线",
            "wifi" => "无线",
            "wwan" | "gsm" => "移动网络",
            "bluetooth" => "蓝牙",
            _ => "其他",
        }
    }

    pub fn is_wireless(&self) -> bool {
        matches!(self.kind.as_str(), "wifi" | "wwan" | "gsm")
    }

    pub fn state_zh(&self) -> &'static str {
        match self.state.as_str() {
            "connected" => "已连接",
            "connecting" => "正在连接",
            "disconnecting" => "正在断开",
            "disconnected" => "未连接",
            "unavailable" => "不可用",
            "unmanaged" => "未托管",
            "unavailable (firmware missing)" => "不可用（缺固件）",
            _ => "未知",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0–100
    pub signal: u8,
    /// `WPA2` / `WPA1 WPA2` / ``（开放）
    pub security: String,
    pub active: bool,
}

impl WifiNetwork {
    pub fn secured(&self) -> bool {
        !self.security.trim().is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ipv4 {
    pub addresses: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
}

// ---- 查询 ----------------------------------------------------------------

pub fn available() -> bool {
    nmcli(&["-t", "-f", "STATE", "general"]).is_some()
}

pub fn general() -> Option<General> {
    // 字段名就是 `WIFI` / `WIFI-HW`：`GENERAL.WIFI` 只有 `nmcli general status` 才认，
    // 而且 `general` 子命令不接受 `--escape`（会直接报"不能理解参数"）。
    let text = nmcli(&["-t", "-f", "STATE,WIFI,WIFI-HW", "general"])?;
    parse_general(&text)
}

pub fn devices() -> Vec<Device> {
    nmcli(&["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device", "status"])
        .map(|text| parse_devices(&text))
        .unwrap_or_default()
}

pub fn wifi_networks() -> Vec<WifiNetwork> {
    // 列表本身就包含一次扫描；`--rescan no` 避免在设置里每刷新一次都扫
    nmcli(&["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"])
        .map(|text| parse_wifi(&text))
        .unwrap_or_default()
}

pub fn ipv4(device: &str) -> Option<Ipv4> {
    let text = nmcli(&["-t", "-f", "IP4.ADDRESS,IP4.GATEWAY,IP4.DNS", "device", "show", device])?;
    Some(parse_ipv4(&text))
}

// ---- 操作 ----------------------------------------------------------------

/// 主动扫一次（设置里的「重新扫描」）。列表默认不扫，避免每刷新一次都扰民。
pub fn rescan_wifi() -> Result<(), String> {
    run(&["device", "wifi", "rescan"])
}

pub fn set_wifi_enabled(enabled: bool) -> Result<(), String> {
    run(&["radio", "wifi", if enabled { "on" } else { "off" }])
}

pub fn connect_wifi(ssid: &str, password: Option<&str>) -> Result<(), String> {
    match password {
        Some(password) if !password.is_empty() => run(&[
            "device", "wifi", "connect", ssid, "password", password,
        ]),
        _ => run(&["device", "wifi", "connect", ssid]),
    }
}

pub fn disconnect(device: &str) -> Result<(), String> {
    run(&["device", "disconnect", device])
}

pub fn connect_device(device: &str) -> Result<(), String> {
    run(&["device", "connect", device])
}

// ---- 进程与解析 ----------------------------------------------------------

fn nmcli(args: &[&str]) -> Option<String> {
    let output = Command::new("nmcli").args(args).output().ok()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        warn!(args = ?args, stderr = stderr.trim(), "nmcli 返回失败");
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run(args: &[&str]) -> Result<(), String> {
    match Command::new("nmcli").args(args).output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("nmcli 失败：{}", stderr.trim()))
        }
        Err(err) => Err(format!("执行 nmcli 失败：{err}")),
    }
}

/// `nmcli -t` 的转义：`\:` 是冒号，`\\` 是反斜杠。
pub fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some('n') => current.push('\n'),
                Some(other) => current.push(other),
                None => current.push('\\'),
            },
            ':' => {
                fields.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

pub fn parse_general(text: &str) -> Option<General> {
    let line = text.lines().next()?;
    let fields = split_terse(line);
    // `general` 的 terse 输出：connected:disabled:enabled
    let state = fields.first()?.trim().to_string();
    let wifi_enabled = fields.get(1).map(|value| value.trim() == "enabled").unwrap_or(false);
    let wifi_hardware = fields
        .get(2)
        .map(|value| value.trim() != "missing" && value.trim() != "absent")
        .unwrap_or(true);
    Some(General { state, wifi_enabled, wifi_hardware })
}

pub fn parse_devices(text: &str) -> Vec<Device> {
    let mut devices: Vec<Device> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let fields = split_terse(line);
            if fields.len() < 4 {
                return None;
            }
            let device = Device {
                name: fields[0].trim().to_string(),
                kind: fields[1].trim().to_string(),
                state: fields[2].trim().to_string(),
                connection: fields[3].trim().to_string(),
            };
            (!is_noise(&device)).then_some(device)
        })
        .collect();

    // 有线/无线在前（用户看得懂的），其余按名字
    devices.sort_by(|a, b| {
        rank(&a.kind)
            .cmp(&rank(&b.kind))
            .then_with(|| a.name.cmp(&b.name))
    });
    devices
}

/// 容器/虚拟化会造出几十个 veth、docker0、virbr0——设置里不该出现。
fn is_noise(device: &Device) -> bool {
    if device.state == "unmanaged" {
        return true;
    }
    if !matches!(device.kind.as_str(), "ethernet" | "wifi" | "wwan" | "gsm" | "bluetooth") {
        return true;
    }
    let name = device.name.as_str();
    name == "lo"
        || name.starts_with("veth")
        || name.starts_with("br-")
        || name.starts_with("virbr")
        || name == "docker0"
        || name.starts_with("tun")
        || name.starts_with("tap")
}

fn rank(kind: &str) -> u8 {
    match kind {
        "wifi" => 0,
        "ethernet" => 1,
        "wwan" | "gsm" | "bluetooth" => 2,
        _ => 3,
    }
}

pub fn parse_wifi(text: &str) -> Vec<WifiNetwork> {
    let mut networks: Vec<WifiNetwork> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let fields = split_terse(line);
            if fields.len() < 4 {
                return None;
            }
            let ssid = fields[1].trim().to_string();
            // 隐藏网络的 SSID 是空的：不列出来（也没法点）
            if ssid.is_empty() {
                return None;
            }
            let signal = fields[2].trim().parse::<u8>().unwrap_or(0).min(100);
            Some(WifiNetwork {
                active: !fields[0].trim().is_empty(),
                ssid,
                signal,
                security: fields[3].trim().to_string(),
            })
        })
        .collect();

    // 已连接在前，然后信号从强到弱
    networks.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| b.signal.cmp(&a.signal)));
    // 同名 SSID 只留最强的那个（多 BSSID 的场景）。排序后前面的一定更强，
    // 所以按"第一次出现"保留；`dedup_by` 只能处理相邻项，这里不能用。
    let mut seen: Vec<String> = Vec::new();
    networks.retain(|network| {
        if seen.iter().any(|ssid| ssid == &network.ssid) {
            return false;
        }
        seen.push(network.ssid.clone());
        true
    });
    networks
}

pub fn parse_ipv4(text: &str) -> Ipv4 {
    let mut ipv4 = Ipv4::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if key.starts_with("IP4.ADDRESS") {
            ipv4.addresses.push(value.to_string());
        } else if key == "IP4.GATEWAY" {
            ipv4.gateway = Some(value.to_string());
        } else if key.starts_with("IP4.DNS") && !ipv4.dns.iter().any(|dns| dns == value) {
            ipv4.dns.push(value.to_string());
        }
    }
    ipv4
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "\
enp5s0:ethernet:connected:Wired connection 1
br-650d6fbd124f:bridge:connected (externally):br-650d6fbd124f
docker0:bridge:connected (externally):docker0
lo:loopback:connected (externally):lo
wlp4s0:wifi:unavailable:
veth079b72c:ethernet:unmanaged:
neko-tun:tun:connected (externally):neko-tun
";

    #[test]
    fn terse_split_handles_escapes() {
        assert_eq!(split_terse(r"a:b\:c"), vec!["a", "b:c"]);
        assert_eq!(split_terse(r"a\\b:c"), vec![r"a\b", "c"]);
        assert_eq!(split_terse("single"), vec!["single"]);
        assert_eq!(split_terse("trailing:"), vec!["trailing", ""]);
    }

    #[test]
    fn container_noise_is_filtered_out() {
        let devices = parse_devices(DEVICES);
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["wlp4s0", "enp5s0"], "无线在前、有线在后，虚拟设备全丢");
        // 保留"不可用"的无线网卡：用户需要看到它并可以打开 radio
        assert_eq!(devices[0].state_zh(), "不可用");
        assert_eq!(devices[0].kind_zh(), "无线");
        assert_eq!(devices[1].kind_zh(), "有线");
    }

    #[test]
    fn console_text_and_state_translation() {
        assert_eq!(parse_general("connected:disabled:enabled").unwrap(), General {
            state: "connected".into(),
            wifi_enabled: false,
            wifi_hardware: true,
        });
        assert!(!parse_general("disconnected:enabled:missing").unwrap().wifi_hardware);
        assert!(parse_general("").is_none());
    }

    #[test]
    fn wifi_list_parsing() {
        let text = "\
*:Office 5G:87:WPA2
:Office 5G:40:WPA2
:Cafe\\:Guest:55:
:Hidden:20:WPA2
";
        let networks = parse_wifi(text);
        // 已连接在前；同名只留最强的
        assert_eq!(networks[0].ssid, "Office 5G");
        assert!(networks[0].active);
        assert_eq!(networks[0].signal, 87);
        assert_eq!(networks.len(), 3, "{networks:?}");
        let cafe = networks.iter().find(|n| n.ssid == "Cafe:Guest").expect("转义冒号");
        assert!(!cafe.secured());
        assert!(networks.iter().any(|n| n.ssid == "Hidden"));
    }

    #[test]
    fn ipv4_parsing() {
        let text = "\
IP4.ADDRESS[1]:192.168.3.128/24
IP4.GATEWAY:192.168.3.1
IP4.DNS[1]:192.168.3.1
IP4.DNS[2]:1.1.1.1
IP4.DNS[2]:1.1.1.1
";
        let ipv4 = parse_ipv4(text);
        assert_eq!(ipv4.addresses, vec!["192.168.3.128/24"]);
        assert_eq!(ipv4.gateway.as_deref(), Some("192.168.3.1"));
        assert_eq!(ipv4.dns, vec!["192.168.3.1", "1.1.1.1"], "重复的 DNS 只留一份");
    }

    #[test]
    fn empty_output_is_harmless() {
        assert!(parse_devices("").is_empty());
        assert!(parse_wifi("").is_empty());
        assert_eq!(parse_ipv4(""), Ipv4::default());
    }
}
