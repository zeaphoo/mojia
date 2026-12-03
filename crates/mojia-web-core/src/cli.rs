//! 命令行参数。
//!
//! 只解析我们自己的参数，然后把 `GtkApplication` 的启动参数收窄成
//! `["mojia-web"]`（与 `mojia-terminal` 一样的做法：不把 `--engine` 交给 GApplication）。

use std::fmt;

/// 引擎后端。`Stub` 用于**无 WebKit / 无显示器**的环境（CI、UI 回归），窗口标题会带 `[stub]`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineMode {
    WebKit,
    Stub,
}

impl EngineMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::WebKit => "webkit",
            Self::Stub => "stub",
        }
    }
}

impl fmt::Display for EngineMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// 要打开的目标（URL / 搜索词 / 本地路径），空 = 起始页
    pub target: Option<String>,
    pub engine: Option<EngineMode>,
    pub new_window: bool,
    /// 隐私窗口（ephemeral 会话：不落历史/会话/权限）
    pub private: bool,
    /// `--engine stub` 的假页面用的标题（测试/截图用）
    pub stub_title: Option<String>,
}

impl RunOptions {
    pub fn engine(&self) -> EngineMode {
        self.engine.unwrap_or(EngineMode::WebKit)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliAction {
    Help,
    Version,
    Run(RunOptions),
}

pub const USAGE: &str = "\
mojia-web —— Mojia 的浏览器（GTK4 + WebKitGTK 6.0）

用法：mojia-web [选项] [URL | 搜索词 | 路径]

选项：
  -h, --help              显示帮助
  -V, --version           显示版本
      --engine <NAME>     引擎：webkit（默认）| stub（假页面，用于无 WebKit/无显示器的测试）
      --stub-title <TEXT> --engine stub 时假页面的标题
  -n, --new-window        新开一个窗口（已运行时走单实例转发）
  -p, --private           隐私窗口（不写历史/会话/权限，关掉即清）
  --                      之后的参数当作目标（可用来打开以 `-` 开头的文件名）

例：
  mojia-web                          # 起始页
  mojia-web example.com              # 补 https://
  mojia-web 'rust 生命周期'           # 用默认搜索引擎搜
  mojia-web ~/notes/a.md             # 本地文件
  mojia-web --private example.com     # 隐私窗口
  mojia-web --engine stub --stub-title stok
";

pub fn parse(args: &[String]) -> Result<CliAction, String> {
    let mut opts = RunOptions::default();
    let mut only_targets = false;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        i += 1;

        if only_targets {
            push_target(&mut opts, arg)?;
            continue;
        }

        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--" => only_targets = true,
            "-n" | "--new-window" => opts.new_window = true,
            "-p" | "--private" | "--incognito" => opts.private = true,
            "--engine" => {
                let value = args.get(i).ok_or("--engine 需要一个值（webkit|stub）")?;
                i += 1;
                opts.engine = Some(parse_engine(value)?);
            }
            "--stub-title" => {
                let value = args.get(i).ok_or("--stub-title 需要一个值")?;
                i += 1;
                opts.stub_title = Some(value.clone());
            }
            other if other.starts_with("--engine=") => {
                opts.engine = Some(parse_engine(&other["--engine=".len()..])?);
            }
            other if other.starts_with("--stub-title=") => {
                opts.stub_title = Some(other["--stub-title=".len()..].to_string());
            }
            other if other.starts_with('-') && other != "-" => {
                return Err(format!("未知选项：{other}（用 --help 看用法）"));
            }
            _ => push_target(&mut opts, arg)?,
        }
    }

    Ok(CliAction::Run(opts))
}

fn parse_engine(value: &str) -> Result<EngineMode, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "webkit" | "webkit6" | "webkitgtk" => Ok(EngineMode::WebKit),
        "stub" | "fake" | "none" => Ok(EngineMode::Stub),
        other => Err(format!("未知引擎：{other}（webkit|stub）")),
    }
}

/// 只接受一个目标：第二个非选项参数是用户手滑，早点报错比悄悄忽略好
fn push_target(opts: &mut RunOptions, arg: &str) -> Result<(), String> {
    if opts.target.is_some() {
        return Err(format!("只能给一个目标，多出来的是：{arg}"));
    }
    opts.target = Some(arg.to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_is_run_with_defaults() {
        let action = parse(&[]).unwrap();
        let CliAction::Run(opts) = action else {
            panic!("expected Run")
        };
        assert_eq!(opts.target, None);
        assert_eq!(opts.engine(), EngineMode::WebKit);
        assert!(!opts.new_window);
    }

    #[test]
    fn target_only() {
        let CliAction::Run(opts) = parse(&args(&["example.com"])).unwrap() else {
            panic!()
        };
        assert_eq!(opts.target.as_deref(), Some("example.com"));
    }

    #[test]
    fn engine_flag_both_spellings() {
        for argv in [
            args(&["--engine", "stub"]),
            args(&["--engine=stub"]),
            args(&["--engine", "STUB"]),
        ] {
            let CliAction::Run(opts) = parse(&argv).unwrap() else {
                panic!()
            };
            assert_eq!(opts.engine(), EngineMode::Stub);
        }
    }

    #[test]
    fn private_flag_and_new_window_together() {
        let CliAction::Run(opts) =
            parse(&args(&["--private", "-n", "example.com"])).unwrap()
        else {
            panic!()
        };
        assert!(opts.private);
        assert!(opts.new_window);
        assert_eq!(opts.target.as_deref(), Some("example.com"));
    }

    #[test]
    fn unknown_option_is_an_error() {
        assert!(parse(&args(&["--nope"])).is_err());
    }

    #[test]
    fn double_dash_allows_dash_targets() {
        let CliAction::Run(opts) = parse(&args(&["--", "-weird.md"])).unwrap() else {
            panic!()
        };
        assert_eq!(opts.target.as_deref(), Some("-weird.md"));
    }

    #[test]
    fn two_targets_are_rejected() {
        assert!(parse(&args(&["a.com", "b.com"])).is_err());
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(parse(&args(&["-h"])).unwrap(), CliAction::Help);
        assert_eq!(parse(&args(&["--version"])).unwrap(), CliAction::Version);
    }
}
