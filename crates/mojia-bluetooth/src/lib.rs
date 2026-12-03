//! 蓝牙：适配器、已知设备、连接/配对/扫描。
//!
//! 走 `bluetoothctl`（和 `nmcli`/`pactl` 同一个套路）：BlueZ 的 D-Bus 接口不难，
//! 但**配对要注册 agent**（PIN/确认弹窗），`bluetoothctl` 已经处理了；
//! 我们解析它稳定的文本输出。
//!
//! 边界（docs/22 §2.4）：设备/配对/连接 + 适配器开关；
//! 不碰 profile 细节（A2DP/HFP 切换、codec）。

use std::collections::HashSet;
use std::process::Command;
use std::time::Duration;

use tracing::warn;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub address: String,
    pub name: String,
    pub powered: bool,
    pub discoverable: bool,
    pub pairable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub address: String,
    pub name: String,
    /// `Icon:` 字段（`audio-headphones` / `input-mouse` / `phone`…）
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
}

impl Device {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.address
        } else {
            &self.name
        }
    }

    pub fn kind_zh(&self) -> &'static str {
        match self.icon.as_str() {
            icon if icon.starts_with("audio-") => "音频",
            icon if icon.starts_with("input-") => "输入设备",
            "phone" => "手机",
            "computer" => "电脑",
            "printer" => "打印机",
            "camera-photo" | "camera-video" => "相机",
            "keyboard" | "input-keyboard" => "键盘",
            "mouse" | "input-mouse" => "鼠标",
            "" => "蓝牙设备",
            _ => "其他",
        }
    }
}

// ---- 查询 ----------------------------------------------------------------

pub fn available() -> bool {
    adapter().is_some()
}

pub fn adapter() -> Option<Adapter> {
    let text = run_capture(&["show"])?;
    parse_adapter(&text)
}

/// 已知设备（已配对 + 扫描到过的），已连接/已配对优先。
pub fn devices() -> Vec<Device> {
    let Some(text) = run_capture(&["devices"]) else { return Vec::new() };
    let known = parse_devices(&text);

    let paired: HashSet<String> = run_capture(&["devices", "Paired"])
        .map(|text| parse_devices(&text).into_iter().map(|(address, _)| address).collect())
        .unwrap_or_default();

    let mut devices: Vec<Device> = known
        .into_iter()
        .map(|(address, name)| {
            let info = run_capture(&["info", &address]).map(|text| parse_info(&text)).unwrap_or_default();
            Device {
                paired: paired.contains(&address) || info.paired,
                connected: info.connected,
                icon: info.icon,
                name: if info.name.is_empty() { name } else { info.name },
                address,
            }
        })
        .collect();

    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase()))
    });
    devices
}

// ---- 操作 ----------------------------------------------------------------

pub fn set_powered(on: bool) -> Result<(), String> {
    run(&["power", if on { "on" } else { "off" }])
}

pub fn set_discoverable(on: bool) -> Result<(), String> {
    run(&["discoverable", if on { "on" } else { "off" }])
}

pub fn connect(address: &str) -> Result<(), String> {
    run(&["connect", address])
}

pub fn disconnect(address: &str) -> Result<(), String> {
    run(&["disconnect", address])
}

/// 配对：`--timeout` 防止设备没响应时把界面卡死（调用方仍应放后台线程）。
pub fn pair(address: &str, timeout: Duration) -> Result<(), String> {
    let seconds = timeout.as_secs().clamp(5, 60).to_string();
    run(&["--timeout", &seconds, "pair", address])
}

/// 取消配对（移除设备记录）。
pub fn remove(address: &str) -> Result<(), String> {
    run(&["remove", address])
}

/// 扫描 N 秒（**阻塞**，调用方自己放后台线程）。
pub fn scan_for(seconds: u32) -> Result<(), String> {
    let seconds = seconds.clamp(2, 30).to_string();
    // 扫描本身会输出发现日志，这里只关心它有没有正常结束
    run(&["--timeout", &seconds, "scan", "on"])
}

// ---- 进程与解析 ----------------------------------------------------------

fn run_capture(args: &[&str]) -> Option<String> {
    let output = Command::new("bluetoothctl").args(args).output().ok()?;
    if !output.status.success() {
        warn!(args = ?args, "bluetoothctl 返回失败");
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run(args: &[&str]) -> Result<(), String> {
    match Command::new("bluetoothctl").args(args).output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            // bluetoothctl 把错误也打在 stdout 里（`Failed to connect: ...`）
            let message = if stderr.trim().is_empty() { stdout } else { stderr };
            Err(format!("bluetoothctl 失败：{}", message.trim()))
        }
        Err(err) => Err(format!("执行 bluetoothctl 失败：{err}")),
    }
}

pub fn parse_adapter(text: &str) -> Option<Adapter> {
    let mut address = None;
    let mut name = String::new();
    let mut powered = false;
    let mut discoverable = false;
    let mut pairable = false;

    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Controller ") {
            address = Some(rest.split_whitespace().next().unwrap_or_default().to_string());
            continue;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key.trim() {
            "Name" | "Alias" if name.is_empty() => name = value.to_string(),
            "Powered" => powered = value == "yes",
            "Discoverable" => discoverable = value == "yes",
            "Pairable" => pairable = value == "yes",
            _ => {}
        }
    }

    Some(Adapter { address: address?, name, powered, discoverable, pairable })
}

/// `Device AA:BB:CC:DD:EE:FF Some Name` → (address, name)
pub fn parse_devices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Device ")?;
            let (address, name) = match rest.split_once(' ') {
                Some((address, name)) => (address, name),
                None => (rest, ""),
            };
            Some((address.to_string(), name.trim().to_string()))
        })
        .filter(|(address, _)| address.split(':').count() == 6)
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
}

pub fn parse_info(text: &str) -> Info {
    let mut info = Info::default();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(':') else { continue };
        let value = value.trim();
        match key.trim() {
            "Name" | "Alias" if info.name.is_empty() => info.name = value.to_string(),
            "Icon" => info.icon = value.to_string(),
            "Paired" => info.paired = value == "yes",
            "Connected" => info.connected = value == "yes",
            _ => {}
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOW: &str = "\
Controller 38:68:93:F6:38:84 (public)
\tManufacturer: 0x0002 (2)
\tVersion: 0x0a (10)
\tName: ubuntu-A520I-AC
\tAlias: ubuntu-A520I-AC
\tClass: 0x006c0104 (7078148)
\tPowered: yes
\tDiscoverable: no
\tPairable: no
";

    const INFO: &str = "\
Device BC:D0:74:B9:BA:6A (public)
\tName: Magic Trackpad
\tAlias: Magic Trackpad
\tClass: 0x00000594 (1428)
\tIcon: input-tablet
\tPaired: yes
\tTrusted: yes
\tConnected: no
";

    #[test]
    fn parses_adapter() {
        let adapter = parse_adapter(SHOW).expect("应有适配器");
        assert_eq!(adapter.address, "38:68:93:F6:38:84");
        assert_eq!(adapter.name, "ubuntu-A520I-AC");
        assert!(adapter.powered);
        assert!(!adapter.discoverable);
        assert!(!adapter.pairable);
        assert!(parse_adapter("").is_none(), "没有 Controller 行 = 没有适配器");
    }

    #[test]
    fn parses_device_list() {
        let text = "\
Device BC:D0:74:B9:BA:6A Magic Trackpad
Device 2C:07:86:5C:34:E7 HUAWEI FreeBuds SE 4 ANC
Device A8:3B:FD:3B:A0:EE
";
        let devices = parse_devices(text);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0], ("BC:D0:74:B9:BA:6A".into(), "Magic Trackpad".into()));
        assert_eq!(devices[2].1, "", "没名字时留空");
    }

    #[test]
    fn ignores_malformed_lines() {
        let text = "Device not-a-mac Something\nrandom noise\nDevice AA:BB:CC:DD:EE:FF Real\n";
        let devices = parse_devices(text);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].0, "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn parses_info() {
        let info = parse_info(INFO);
        assert_eq!(info.name, "Magic Trackpad");
        assert_eq!(info.icon, "input-tablet");
        assert!(info.paired);
        assert!(!info.connected);
        assert_eq!(parse_info(""), Info::default());
    }

    #[test]
    fn device_kinds_and_names() {
        let make = |name: &str, icon: &str| Device {
            address: "AA:BB:CC:DD:EE:FF".into(),
            name: name.into(),
            icon: icon.into(),
            paired: true,
            connected: false,
        };
        assert_eq!(make("", "audio-headphones").display_name(), "AA:BB:CC:DD:EE:FF");
        assert_eq!(make("Buds", "audio-headphones").kind_zh(), "音频");
        assert_eq!(make("Trackpad", "input-tablet").kind_zh(), "输入设备");
        assert_eq!(make("Phone", "phone").kind_zh(), "手机");
        assert_eq!(make("Odd", "gaming-controller").kind_zh(), "其他");
        assert_eq!(make("Bare", "").kind_zh(), "蓝牙设备");
    }
}
