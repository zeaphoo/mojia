//! CUPS 封装：`lpstat` / `lpoptions` / `cancel` 的文本输出解析。
//!
//! 设置中心的「打印机」面板用它，Shell 将来要挂打印任务气泡也可以复用。
//!
//! **一律 `LC_ALL=C`**：`lpstat` 的输出是本地化的（本机默认中文），
//! 按中文解析等于把系统 locale 焊死进代码；设成 C 之后字段名稳定。
//!
//! 不做的事（都需要 root 或 CUPS 的 admin 授权，`cupsd.conf` 里可配）：
//! 添加/删除打印机、启用/停用队列、改 PPD。这些交给 CUPS 的网页界面（631）。

use std::process::Command;

use tracing::debug;

const CTL: &str = "lpstat";

/// 一个打印队列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    /// CUPS 的原始状态词：`idle` / `processing` / `stopped`
    pub state: String,
    pub enabled: bool,
    pub is_default: bool,
    pub description: Option<String>,
    pub location: Option<String>,
    pub connection: Option<String>,
}

impl Printer {
    /// 中文状态（给 UI 用；未知状态原样返回，别假装认识）。
    pub fn state_zh(&self) -> &str {
        match self.state.as_str() {
            "idle" => "空闲",
            "processing" => "正在打印",
            "stopped" => "已停止",
            other => other,
        }
    }

    /// 一行摘要：`空闲 · 已启用 · 默认`
    pub fn summary_zh(&self) -> String {
        let mut parts = vec![self.state_zh().to_string()];
        parts.push(if self.enabled { "已启用" } else { "已停用" }.to_string());
        if self.is_default {
            parts.push("默认".to_string());
        }
        parts.join(" · ")
    }
}

/// 一个打印任务。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// `lpstat -o` 里的完整 ID（`PDF-15`），取消任务时要原样传回去
    pub id: String,
    pub printer: String,
    pub user: String,
    pub size: Option<u64>,
    pub submitted: String,
}

/// CUPS 在不在（`cupsd` 起没起）。
pub fn available() -> bool {
    run(&["-r"]).is_some_and(|text| text.contains("scheduler is running"))
}

pub fn printers() -> Vec<Printer> {
    let Some(text) = run(&["-p", "-d"]) else { return Vec::new() };
    let default = parse_default(&text);
    let mut printers = parse_printers(&text);
    for printer in &mut printers {
        printer.is_default = default.as_deref() == Some(printer.name.as_str());
        if let Some(details) = run(&["-l", "-p", &printer.name]) {
            let (description, location, connection) = parse_details(&details);
            printer.description = description;
            printer.location = location;
            printer.connection = connection;
        }
    }
    // 默认的排最前，其余按名字
    printers.sort_by(|a, b| {
        b.is_default.cmp(&a.is_default).then_with(|| a.name.cmp(&b.name))
    });
    printers
}

/// 队列里的任务（`lpstat -o` 只列还没打完的）。
pub fn jobs() -> Vec<Job> {
    run(&["-o"]).map(|text| parse_jobs(&text)).unwrap_or_default()
}

/// 设成**当前用户**的默认打印机（写 `~/.cups/lpoptions`，不需要 root）。
///
/// 系统级默认（`lpadmin -d`）要 admin 授权，我们不改——副作用只落在自己身上，
/// 这也正是 GNOME 打印对话框里"默认"的含义。
pub fn set_default(name: &str) -> Result<(), String> {
    run_ok(&["-d", name])
}

/// 取消一个任务。只能取消自己有权限的（CUPS 会拒绝别人的）。
pub fn cancel(job_id: &str) -> Result<(), String> {
    let output = Command::new("cancel").arg(job_id).env("LC_ALL", "C").output();
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if text.is_empty() { format!("cancel {job_id} 失败") } else { text })
        }
        Err(err) => Err(format!("跑不了 cancel：{err}")),
    }
}

// ---- 内部 ----------------------------------------------------------------

fn run(args: &[&str]) -> Option<String> {
    let output = Command::new(CTL).args(args).env("LC_ALL", "C").output().ok()?;
    if !output.status.success() {
        debug!(args = ?args, "lpstat 返回失败");
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

fn run_ok(args: &[&str]) -> Result<(), String> {
    let output = Command::new("lpoptions").args(args).env("LC_ALL", "C").output();
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if text.is_empty() { "lpoptions 失败".to_string() } else { text })
        }
        Err(err) => Err(format!("跑不了 lpoptions：{err}")),
    }
}

/// `system default destination: PDF` / `no system default destination`
pub fn parse_default(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (label, value) = line.split_once(':')?;
        if label.trim() != "system default destination" {
            return None;
        }
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// `printer PDF is idle.  enabled since Thu Sep 15 09:34:19 2026`
/// `printer X is stopped.  disabled since ... reason`
pub fn parse_printers(text: &str) -> Vec<Printer> {
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("printer ")?;
            let (name, rest) = rest.split_once(" is ")?;
            // 状态描述以句号结束，后面是 "enabled/disabled since ..."
            let (state, tail) = rest.split_once('.')?;
            let enabled = tail.contains("enabled") && !tail.contains("disabled");
            Some(Printer {
                name: name.trim().to_string(),
                state: state.trim().to_string(),
                enabled,
                is_default: false,
                description: None,
                location: None,
                connection: None,
            })
        })
        .filter(|printer| !printer.name.is_empty())
        .collect()
}

/// `lpstat -l -p <名字>` 的缩进字段：Description / Location / Connection。
pub fn parse_details(text: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut description = None;
    let mut location = None;
    let mut connection = None;
    for line in text.lines().skip(1) {
        let line = line.trim_start();
        let Some((label, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match label.trim() {
            "Description" => description = Some(value.to_string()),
            "Location" => location = Some(value.to_string()),
            "Connection" => connection = Some(value.to_string()),
            _ => {}
        }
    }
    (description, location, connection)
}

/// `PDF-15 ubuntu 1024 Thu Dec  3 22:00:00 2026`
///
/// 字段之间的日期带空格，所以前三个字段切开、剩下的整体当时间。
pub fn parse_jobs(text: &str) -> Vec<Job> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?.to_string();
            let user = fields.next()?.to_string();
            let size = fields.next().and_then(|size| size.parse::<u64>().ok());
            let submitted = fields.collect::<Vec<_>>().join(" ");
            // `PDF-15` → 队列名 `PDF`
            let printer = id.rsplit_once('-').map(|(name, _)| name)?.to_string();
            Some(Job { id, printer, user, size, submitted })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "\
printer Pantum_MT310W is idle.  enabled since Thu Dec  3 17:00:09 2026
printer PDF is idle.  enabled since Tue Sep 15 09:34:19 2026
system default destination: PDF
";

    #[test]
    fn parses_printers_and_default() {
        let printers = parse_printers(STATUS);
        assert_eq!(printers.len(), 2);
        assert_eq!(printers[0].name, "Pantum_MT310W");
        assert_eq!(printers[0].state, "idle");
        assert!(printers[0].enabled);
        assert_eq!(parse_default(STATUS).as_deref(), Some("PDF"));
    }

    #[test]
    fn no_default_is_none() {
        assert_eq!(parse_default("no system default destination"), None);
        assert_eq!(parse_default(""), None);
    }

    #[test]
    fn parses_stopped_and_disabled_printer() {
        let text = "printer Office is stopped.  disabled since Thu Dec  3 2026 - File \"/usr/lib/cups/filter/foo\" not available";
        let printer = &parse_printers(text)[0];
        assert_eq!(printer.state, "stopped");
        assert!(!printer.enabled, "disabled 不能被 contains(\"enabled\") 骗了");
        assert_eq!(printer.state_zh(), "已停止");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let text = "printer\nprinter X\nprinter X is\nprinter Y is idle.  enabled since today\n";
        let printers = parse_printers(text);
        assert_eq!(printers.len(), 1);
        assert_eq!(printers[0].name, "Y");
    }

    #[test]
    fn parses_details() {
        let text = "\
printer PDF is idle.  enabled since Tue Sep 15 09:34:19 2026
\tDescription: PDF
\tLocation: 实验室
\tConnection: direct
\tInterface: /etc/cups/ppd/PDF.ppd
";
        let (description, location, connection) = parse_details(text);
        assert_eq!(description.as_deref(), Some("PDF"));
        assert_eq!(location.as_deref(), Some("实验室"));
        assert_eq!(connection.as_deref(), Some("direct"));
    }

    #[test]
    fn parses_jobs_with_spaced_date() {
        let text = "PDF-15 ubuntu 1024 Thu Dec  3 22:00:00 2026\nPDF-16 ubuntu 2048 Fri Dec  4 08:00:00 2026\n";
        let jobs = parse_jobs(text);
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "PDF-15");
        assert_eq!(jobs[0].printer, "PDF");
        assert_eq!(jobs[0].user, "ubuntu");
        assert_eq!(jobs[0].size, Some(1024));
        assert_eq!(jobs[0].submitted, "Thu Dec 3 22:00:00 2026");
    }

    #[test]
    fn empty_job_list() {
        assert!(parse_jobs("").is_empty());
    }

    #[test]
    fn summary_mentions_state_enabled_and_default() {
        let printer = Printer {
            name: "PDF".into(),
            state: "idle".into(),
            enabled: true,
            is_default: true,
            description: None,
            location: None,
            connection: None,
        };
        assert_eq!(printer.summary_zh(), "空闲 · 已启用 · 默认");
    }
}
