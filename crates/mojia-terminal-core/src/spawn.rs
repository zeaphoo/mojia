//! 把 profile + 命令行 + 父进程环境，算成一份「要 spawn 什么」。
//!
//! 这里全部是纯计算，真正的 `Pty::spawn_async` 在 UI 层（`mojia-terminal/src/term.rs`）。
//!
//! T0 实测出来的两条事实（`docs/19-terminal-plan.md` §7.2）：
//! 1. VTE 的 `spawn_async(envv: &[])` 是**继承父环境**，不是空环境——
//!    所以要注入 `TERM`/`COLORTERM`/`VTE_VERSION`，必须自己拼一份完整环境；
//! 2. 登录 shell 要走 `G_SPAWN_FILE_AND_ARGV_ZERO`：`argv = ["/bin/bash", "-bash"]`，
//!    否则 `execvp("-bash")` 直接失败。

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use crate::profile::Profile;

/// libvte 的版本号编码（0.76.0 → 7600），和 gnome-terminal 写入 `VTE_VERSION` 的格式一致
pub const VTE_VERSION: &str = "7600";

/// `COLORTERM=truecolor`：告诉子进程支持 24 位色（gnome-terminal 也这么干）
pub const COLORTERM: &str = "truecolor";

/// 一次 spawn 所需的全部信息
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnPlan {
    /// 要执行的程序与参数
    pub argv: Vec<String>,
    /// 需要 `G_SPAWN_FILE_AND_ARGV_ZERO`（登录 shell）
    pub uses_argv_zero: bool,
    pub working_directory: Option<String>,
    /// `KEY=VALUE` 列表（已排序，方便测试与日志）
    pub env: Vec<String>,
}

impl SpawnPlan {
    pub fn argv_refs(&self) -> Vec<&str> {
        self.argv.iter().map(String::as_str).collect()
    }

    pub fn env_refs(&self) -> Vec<&str> {
        self.env.iter().map(String::as_str).collect()
    }

    /// 冒烟测试/日志用：把 argv 拼成一行
    pub fn command_line(&self) -> String {
        self.argv.join(" ")
    }
}

/// 默认 shell：`$SHELL` 是绝对路径就用它，否则 `/bin/sh`
pub fn default_shell(shell_env: Option<&str>) -> String {
    match shell_env.map(str::trim) {
        Some(s) if !s.is_empty() && Path::new(s).is_absolute() => s.to_string(),
        _ => "/bin/sh".to_string(),
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 算出 spawn 计划
///
/// * `command` 非空 → 直接执行它（不经过 shell，和 gnome-terminal `-e` 一致）
/// * 否则执行 profile 的 shell（空则读父环境的 `SHELL`）
pub fn plan(
    profile: &Profile,
    command: &[String],
    working_directory: Option<&str>,
    parent_env: impl IntoIterator<Item = (String, String)>,
) -> SpawnPlan {
    let mut env: BTreeMap<String, String> = parent_env.into_iter().collect();

    let (argv, uses_argv_zero) = if !command.is_empty() {
        (command.to_vec(), false)
    } else {
        let shell = {
            let configured = profile.shell.trim();
            if configured.is_empty() || !Path::new(configured).is_absolute() {
                default_shell(env.get("SHELL").map(String::as_str))
            } else {
                configured.to_string()
            }
        };
        if profile.login_shell {
            (vec![shell.clone(), format!("-{}", basename(&shell))], true)
        } else {
            (vec![shell], false)
        }
    };

    // 这三项必须覆盖父进程的：在终端里跑 `echo $TERM` 要拿到终端自己的值
    env.insert("TERM".into(), profile.term.clone());
    env.insert("COLORTERM".into(), COLORTERM.to_string());
    env.insert("VTE_VERSION".into(), VTE_VERSION.to_string());

    SpawnPlan {
        argv,
        uses_argv_zero,
        working_directory: working_directory.map(str::to_string),
        env: env.into_iter().map(|(k, v)| format!("{k}={v}")).collect(),
    }
}

/// 子进程的退出结果
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitStatus {
    Code(i32),
    Signal(i32),
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(0) => write!(f, "退出码 0"),
            Self::Code(c) => write!(f, "退出码 {c}"),
            Self::Signal(s) => write!(f, "被信号 {s} 终止"),
        }
    }
}

/// 解码 wait 状态。
///
/// VTE 的 `child-exited` 给的是**原始** wait 状态（退出码 7 传过来是 1792），
/// 所以要自己拆：低 7 位是信号号，0 表示正常退出，此时高 8 位才是退出码。
pub fn decode_wait_status(status: i32) -> ExitStatus {
    let signal = status & 0x7f;
    if signal == 0 {
        ExitStatus::Code((status >> 8) & 0xff)
    } else {
        ExitStatus::Signal(signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn env_of(plan: &SpawnPlan) -> BTreeMap<String, String> {
        plan.env
            .iter()
            .filter_map(|kv| {
                kv.split_once('=')
                    .map(|(k, v)| (k.to_string(), v.to_string()))
            })
            .collect()
    }

    #[test]
    fn default_runs_shell() {
        let plan = plan(
            &Profile::default(),
            &[],
            None,
            parent(&[("SHELL", "/bin/bash")]),
        );
        assert_eq!(plan.argv, ["/bin/bash"]);
        assert!(!plan.uses_argv_zero);
        assert_eq!(plan.working_directory, None);
    }

    #[test]
    fn empty_shell_falls_back() {
        // 不是绝对路径 → 不可信，退回 /bin/sh
        let profile = Profile {
            shell: "bash".into(),
            ..Default::default()
        };
        let plan = plan(&profile, &[], Some("/tmp"), parent(&[]));
        assert_eq!(plan.argv, ["/bin/sh"]);
        assert_eq!(plan.working_directory.as_deref(), Some("/tmp"));
    }

    #[test]
    fn profile_shell_wins_over_env() {
        let profile = Profile {
            shell: "/usr/bin/fish".into(),
            ..Default::default()
        };
        let plan = plan(&profile, &[], None, parent(&[("SHELL", "/bin/bash")]));
        assert_eq!(plan.argv, ["/usr/bin/fish"]);
    }

    #[test]
    fn login_shell_uses_argv_zero_flag() {
        let profile = Profile {
            login_shell: true,
            ..Default::default()
        };
        let plan = plan(&profile, &[], None, parent(&[("SHELL", "/bin/bash")]));
        assert_eq!(plan.argv, ["/bin/bash", "-bash"]);
        assert!(plan.uses_argv_zero);
    }

    #[test]
    fn explicit_command_bypasses_shell() {
        // 显式命令时登录 shell 无意义
        let profile = Profile {
            login_shell: true,
            ..Default::default()
        };
        let cmd = vec!["htop".to_string(), "-d".to_string(), "5".to_string()];
        let plan = plan(&profile, &cmd, None, parent(&[("SHELL", "/bin/bash")]));
        assert_eq!(plan.argv, ["htop", "-d", "5"]);
        assert!(!plan.uses_argv_zero);
    }

    #[test]
    fn term_is_injected_and_overrides_parent() {
        let plan = plan(
            &Profile::default(),
            &[],
            None,
            parent(&[("SHELL", "/bin/sh"), ("TERM", "dumb"), ("PATH", "/usr/bin")]),
        );
        let env = env_of(&plan);
        assert_eq!(env["TERM"], "xterm-256color");
        assert_eq!(env["COLORTERM"], "truecolor");
        assert_eq!(env["VTE_VERSION"], "7600");
        // 父进程的其它变量要保留
        assert_eq!(env["PATH"], "/usr/bin");
        assert_eq!(env["SHELL"], "/bin/sh");
    }

    #[test]
    fn wait_status_decoding() {
        // VTE 给的是原始 wait 状态
        assert_eq!(decode_wait_status(0), ExitStatus::Code(0));
        assert_eq!(decode_wait_status(1 << 8), ExitStatus::Code(1));
        assert_eq!(decode_wait_status(7 << 8), ExitStatus::Code(7));
        assert_eq!(decode_wait_status(127 << 8), ExitStatus::Code(127));
        // 被信号杀掉：低 7 位是信号号（SIGTERM=15 / SIGKILL=9）
        assert_eq!(decode_wait_status(15), ExitStatus::Signal(15));
        assert_eq!(decode_wait_status(9), ExitStatus::Signal(9));
        // VTE 在异常路径上也可能直接给 -1
        assert_eq!(decode_wait_status(-1), ExitStatus::Signal(127));
    }

    #[test]
    fn env_is_sorted() {
        let plan = plan(
            &Profile::default(),
            &[],
            None,
            parent(&[("B", "2"), ("A", "1")]),
        );
        let mut sorted = plan.env.clone();
        sorted.sort();
        assert_eq!(plan.env, sorted);
    }

    #[test]
    fn custom_term_is_respected() {
        let profile = Profile {
            term: "screen-256color".into(),
            ..Default::default()
        };
        let plan = plan(&profile, &[], None, parent(&[]));
        assert_eq!(env_of(&plan)["TERM"], "screen-256color");
    }
}
