//! 命令行解析。
//!
//! 语义对齐 gnome-terminal：`-e` / `--` 之后**全是命令**；裸参数也从它开始算命令。
//! 手写而不是用 clap：规则少、行为要精确可控，而且这里就是一层薄解析。

use std::fmt;

pub const USAGE: &str = "\
用法: mojia-terminal [选项] [-e 命令...]
      mojia-terminal [选项] -- 命令 [参数...]

选项:
  --tab                     在已有窗口里开标签（T4 起生效）
  --window                  强制开新窗口（默认）
  -t, --title 标题          设置窗口标题
  -w, --working-directory 目录
                            工作目录（默认继承）
  -M, --maximize            启动时最大化
  -F, --fullscreen          启动时全屏
  -e 命令...                在终端里运行命令（其后所有参数都归命令）
  -h, --help                显示帮助
  -V, --version             显示版本";

/// 打开方式：新窗口 or 已有窗口里的新标签
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenMode {
    #[default]
    Window,
    Tab,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    pub mode: OpenMode,
    /// 空 = 跑 `$SHELL`
    pub command: Vec<String>,
    pub working_directory: Option<String>,
    pub title: Option<String>,
    pub maximize: bool,
    pub fullscreen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliAction {
    Run(RunOptions),
    Help,
    Version,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    UnknownOption(String),
    MissingValue(&'static str),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption(o) => write!(f, "不认识的选项: {o}"),
            Self::MissingValue(o) => write!(f, "选项 {o} 需要一个值"),
        }
    }
}

impl std::error::Error for CliError {}

/// 解析 `std::env::args().skip(1)`
pub fn parse<I, S>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut opts = RunOptions::default();
    let mut it = args.into_iter().map(|s| s.as_ref().to_string()).peekable();

    while let Some(arg) = it.next() {
        // 命令分隔符：后面全是命令
        if arg == "--" || arg == "-e" || arg == "--command" {
            opts.command.extend(it);
            break;
        }

        // `--key=value` 形式
        if let Some(rest) = arg.strip_prefix("--title=") {
            opts.title = Some(rest.to_string());
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--working-directory=") {
            opts.working_directory = Some(rest.to_string());
            continue;
        }

        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--tab" => opts.mode = OpenMode::Tab,
            "--window" => opts.mode = OpenMode::Window,
            "-M" | "--maximize" => opts.maximize = true,
            "-F" | "--fullscreen" => opts.fullscreen = true,
            "-t" | "--title" => {
                opts.title = Some(it.next().ok_or(CliError::MissingValue("--title"))?);
            }
            "-w" | "--working-directory" => {
                opts.working_directory = Some(
                    it.next()
                        .ok_or(CliError::MissingValue("--working-directory"))?,
                );
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(CliError::UnknownOption(other.to_string()));
            }
            // 裸参数：从它开始都是命令（gnome-terminal 也是这样）
            other => {
                opts.command.push(other.to_string());
                opts.command.extend(it);
                break;
            }
        }
    }

    Ok(CliAction::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> RunOptions {
        match parse(args).expect("解析失败") {
            CliAction::Run(opts) => opts,
            other => panic!("期望 Run，得到 {other:?}"),
        }
    }

    #[test]
    fn no_args_opens_window_with_shell() {
        let opts = run(&[]);
        assert_eq!(opts.mode, OpenMode::Window);
        assert!(opts.command.is_empty());
        assert_eq!(opts.working_directory, None);
        assert!(!opts.maximize && !opts.fullscreen);
    }

    #[test]
    fn tab_and_window_flags() {
        assert_eq!(run(&["--tab"]).mode, OpenMode::Tab);
        assert_eq!(run(&["--tab", "--window"]).mode, OpenMode::Window);
    }

    #[test]
    fn dash_e_takes_everything_after() {
        let opts = run(&["--tab", "-e", "vim", "-u", "NONE", "file"]);
        assert_eq!(opts.command, ["vim", "-u", "NONE", "file"]);
        assert_eq!(opts.mode, OpenMode::Tab);
    }

    #[test]
    fn double_dash_takes_everything_after() {
        let opts = run(&["--title", "x", "--", "htop", "-d", "5"]);
        assert_eq!(opts.title.as_deref(), Some("x"));
        assert_eq!(opts.command, ["htop", "-d", "5"]);
    }

    #[test]
    fn bare_arg_starts_command() {
        let opts = run(&["htop"]);
        assert_eq!(opts.command, ["htop"]);
    }

    #[test]
    fn title_and_working_directory() {
        let opts = run(&["-t", "build", "--working-directory=/tmp/x"]);
        assert_eq!(opts.title.as_deref(), Some("build"));
        assert_eq!(opts.working_directory.as_deref(), Some("/tmp/x"));

        let opts = run(&["--title=日志", "-w", "/var/log"]);
        assert_eq!(opts.title.as_deref(), Some("日志"));
        assert_eq!(opts.working_directory.as_deref(), Some("/var/log"));
    }

    #[test]
    fn maximize_and_fullscreen() {
        let opts = run(&["-M", "-F"]);
        assert!(opts.maximize && opts.fullscreen);
    }

    #[test]
    fn help_and_version() {
        assert_eq!(parse(["-h"]).unwrap(), CliAction::Help);
        assert_eq!(parse(["--help"]).unwrap(), CliAction::Help);
        assert_eq!(parse(["-V"]).unwrap(), CliAction::Version);
        assert_eq!(parse(["--version"]).unwrap(), CliAction::Version);
        // 前面有别的选项也要认
        assert_eq!(parse(["--tab", "--version"]).unwrap(), CliAction::Version);
    }

    #[test]
    fn errors() {
        assert_eq!(
            parse(["--nope"]).unwrap_err(),
            CliError::UnknownOption("--nope".into())
        );
        assert_eq!(
            parse(["--title"]).unwrap_err(),
            CliError::MissingValue("--title")
        );
        assert_eq!(
            parse(["-w"]).unwrap_err(),
            CliError::MissingValue("--working-directory")
        );
    }

    #[test]
    fn single_dash_is_a_command() {
        // 单独的 "-" 是合法的命令名（有些工具用它表示 stdin/stdout）
        assert_eq!(run(&["-"]).command, ["-"]);
    }
}
