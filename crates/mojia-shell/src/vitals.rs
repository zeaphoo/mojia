//! Vitals：面板上的 CPU / 内存 / 温度指示。
//!
//! 对应 GNOME 的 Vitals 扩展。它是"内建 panel item"的第一个样板：
//! 读 `/proc` 与 `/sys/class/hwmon`，不依赖任何 D-Bus 服务。
//!
//! 数据解析都写成纯函数并有单元测试——这类"\*nix 文本格式"最容易悄悄读错字段。

use std::{cell::RefCell, fs, rc::Rc};

use gtk::prelude::*;

/// `/proc/stat` 里 cpu 行的时间片
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTimes {
    /// 有意义的（非 idle）时间片总和
    pub busy: u64,
    /// idle + iowait
    pub idle: u64,
}

impl CpuTimes {
    /// 两次采样之间的 CPU 占用百分比
    pub fn usage_percent(self, later: CpuTimes) -> Option<f64> {
        let busy = later.busy.saturating_sub(self.busy);
        let idle = later.idle.saturating_sub(self.idle);
        let total = busy + idle;
        if total == 0 {
            return None;
        }
        Some(busy as f64 * 100.0 / total as f64)
    }
}

/// 解析 `/proc/stat` 的第一行（`cpu  user nice system idle iowait irq softirq steal ...`）
pub fn parse_cpu_times(stat: &str) -> Option<CpuTimes> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|field| field.parse().ok())
        .collect();
    if fields.len() < 5 {
        return None;
    }

    // user nice system idle iowait irq softirq steal guest guest_nice
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    // 其余都算忙；guest 已经被算进 user，跳过最后两个避免重复计数
    let busy = fields[0] + fields[1] + fields[2]
        + fields.get(5).copied().unwrap_or(0)
        + fields.get(6).copied().unwrap_or(0)
        + fields.get(7).copied().unwrap_or(0);

    Some(CpuTimes { busy, idle })
}

/// 解析 `/proc/meminfo`，返回"已用百分比"。
///
/// 已用 = MemTotal − MemAvailable（和 `free` 的算法一致；不用 MemFree，因为缓存会被算成"已用"）
pub fn parse_mem_percent(meminfo: &str) -> Option<f64> {
    let mut total = None;
    let mut available = None;

    for line in meminfo.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(value) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => total = Some(value),
            "MemAvailable:" => available = Some(value),
            _ => {}
        }
    }

    let total = total?;
    let available = available?;
    if total == 0 {
        return None;
    }
    let used = total.saturating_sub(available);
    Some(used as f64 * 100.0 / total as f64)
}

/// 最高温度（摄氏度）：扫 `/sys/class/hwmon/*/temp*_input`。
///
/// 有的传感器会返回离谱的值（未接传感器 = 0 或超大），这里只接受 1..=110 度。
pub fn read_max_temp() -> Option<f64> {
    let mut best: Option<f64> = None;

    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("temp") || !name.ends_with("_input") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(file.path()) else {
                continue;
            };
            let Ok(millidegrees) = raw.trim().parse::<i64>() else {
                continue;
            };
            let celsius = millidegrees as f64 / 1000.0;
            if (1.0..=110.0).contains(&celsius) && best.map(|b| celsius > b).unwrap_or(true) {
                best = Some(celsius);
            }
        }
    }
    best
}

fn read_cpu_times() -> Option<CpuTimes> {
    parse_cpu_times(&fs::read_to_string("/proc/stat").ok()?)
}

fn read_mem_percent_now() -> Option<f64> {
    parse_mem_percent(&fs::read_to_string("/proc/meminfo").ok()?)
}

/// 面板上的 Vitals 组件
pub struct Vitals {
    label: gtk::Label,
    previous: RefCell<Option<CpuTimes>>,
    text: Rc<RefCell<String>>,
}

impl Vitals {
    pub fn new() -> Rc<Self> {
        let label = gtk::Label::new(Some("—"));
        label.add_css_class("panel-item");
        label.add_css_class("vitals");
        label.set_valign(gtk::Align::Center);
        label.set_tooltip_text(Some("CPU / 内存 / 温度"));

        let vitals = Rc::new(Vitals {
            label,
            previous: RefCell::new(None),
            text: Rc::new(RefCell::new(String::new())),
        });

        vitals.tick();
        Vitals::install_timer(&vitals);
        vitals
    }

    pub fn widget(&self) -> &gtk::Label {
        &self.label
    }

    fn tick(&self) {
        crate::diag::phase("vitals");
        let previous = *self.previous.borrow();
        let current = read_cpu_times();
        if let Some(now) = current {
            *self.previous.borrow_mut() = Some(now);
        }
        let cpu = match (previous, current) {
            (Some(prev), Some(now)) => prev.usage_percent(now),
            _ => None,
        };
        let mem = read_mem_percent_now();
        let temp = read_max_temp();

        let mut parts = Vec::new();
        if let Some(cpu) = cpu {
            parts.push(format!("CPU {cpu:.0}%"));
        }
        if let Some(mem) = mem {
            parts.push(format!("MEM {mem:.0}%"));
        }
        if let Some(temp) = temp {
            parts.push(format!("{temp:.0}°C"));
        }

        let text = if parts.is_empty() {
            "—".to_string()
        } else {
            parts.join("  ")
        };

        tracing::trace!(?cpu, ?mem, ?temp, "vitals 采样");
        crate::diag::note_vitals(&text);
        let mut cached = self.text.borrow_mut();
        if *cached != text {
            *cached = text.clone();
            self.label.set_text(&text);
        }
    }

    fn install_timer(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        // 2 秒一次：CPU 采样太密没有意义，太疏又会感觉"卡住"
        crate::timers::forever(std::time::Duration::from_secs(2), move || match weak.upgrade() {
            Some(vitals) => {
                vitals.tick();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cpu_line() {
        let stat = "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 1 2 3 4\nintr 0\n";
        let times = parse_cpu_times(stat).unwrap();
        assert_eq!(times.busy, 200);
        assert_eq!(times.idle, 800);
    }

    #[test]
    fn parse_cpu_line_with_iowait() {
        // iowait 必须算进 idle，否则 CPU 占用会被高估
        let stat = "cpu  10 0 10 70 10 0 0 0\n";
        let times = parse_cpu_times(stat).unwrap();
        assert_eq!(times.busy, 20);
        assert_eq!(times.idle, 80);
    }

    #[test]
    fn cpu_usage_between_samples() {
        let a = CpuTimes { busy: 100, idle: 900 };
        let b = CpuTimes { busy: 200, idle: 1000 };
        // 新增 100 busy / 100 idle → 50%
        assert_eq!(a.usage_percent(b), Some(50.0));
        assert_eq!(a.usage_percent(a), None, "没有时间片流逝就没有数据");
    }

    #[test]
    fn parse_meminfo() {
        let info = "MemTotal:       16000000 kB\nMemFree:  1000000 kB\nMemAvailable:   8000000 kB\n";
        let percent = parse_mem_percent(info).unwrap();
        assert!((percent - 50.0).abs() < 0.01);
    }

    #[test]
    fn parse_meminfo_missing_available() {
        assert_eq!(parse_mem_percent("MemTotal: 100 kB\n"), None);
    }

    #[test]
    fn parse_garbage_is_harmless() {
        assert_eq!(parse_cpu_times(""), None);
        assert_eq!(parse_cpu_times("cpu 1 2\n"), None);
        assert_eq!(parse_mem_percent(""), None);
    }
}
