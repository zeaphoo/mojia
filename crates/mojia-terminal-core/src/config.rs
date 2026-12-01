//! 配置文件：`$XDG_CONFIG_HOME/mojia/terminal/config.toml`（默认 `~/.config/...`）。
//!
//! 设计取舍（见 `docs/19-terminal-plan.md` §5）：
//! - 用 TOML 而不是 dconf：可 diff、可移植、可单测；只在**读**默认值时看一眼 gsettings。
//! - **解析失败绝不覆盖用户文件**：退回内置默认值并在 stderr 报警。
//! - 首次运行写一份带注释的模板；之后的保存会重写成无注释版本（`toml` 不保留注释）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::keymap::{Action, Keymap};
use crate::profile::{CursorBlink, CursorShape, Profile};
use crate::theme::{self, Palette, Rgb};

/// 首次运行时写出的模板（保留注释，方便用户手改）
pub const DEFAULT_CONFIG: &str = r##"# mojia-terminal 配置
# 位置：$XDG_CONFIG_HOME/mojia/terminal/config.toml（默认 ~/.config/...）
# 改完重启终端生效；[theme] 的颜色改了会立刻作用到新开的标签。

[window]
columns = 80
rows = 24
scrollback_lines = 10000        # 0 = 无限

[font]
name = "Monospace 12"
use_system = false              # true 时用系统的等宽字体（gsettings monospace-font-name）

[theme]
scheme = "auto"                 # auto | light | dark
preset = "gnome"                # gnome | tango
bold_is_bright = false
cursor_shape = "block"          # block | ibeam | underline
cursor_blink = "system"         # system | on | off
allow_hyperlink = true
opacity = 1.0                   # 0.3–1.0；合成器不支持透明时会自动不透明

# 留空则按 scheme 自动选：深色 #d0cfcc on #171421 / 浅色 #171421 on #ffffff
# foreground = "#d0cfcc"
# background = "#171421"

[shell]
command = ""                    # 空 = 读 $SHELL，再退到 /bin/sh
login_shell = false
term = "xterm-256color"

# 键位：留空 = 用内置的 gnome-terminal 默认值；只写要改的那几条即可
# [keys]
# "new-tab" = "<Control><Shift>t"
# "close-tab" = "<Control><Shift>w"
# "copy" = "<Control><Shift>c"
# "paste" = "<Control><Shift>v"
# "zoom-in" = "<Control>plus"
# "zoom-out" = "<Control>minus"
# "zoom-reset" = "<Control>0"
# "find" = "<Control><Shift>f"
# "fullscreen" = "F11"
# "quit" = "<Control><Shift>q"
"##;

/// 整份配置
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: WindowSection,
    pub font: FontSection,
    pub theme: ThemeSection,
    pub shell: ShellSection,
    /// 动作名 → 键位（例如 `"new-tab" = "<Control><Shift>t"`）
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSection {
    pub columns: u32,
    pub rows: u32,
    pub scrollback_lines: u32,
}

impl Default for WindowSection {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
            scrollback_lines: 10_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSection {
    pub name: String,
    pub use_system: bool,
}

impl Default for FontSection {
    fn default() -> Self {
        Self {
            name: "Monospace 12".into(),
            use_system: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    #[default]
    Gnome,
    Tango,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeSection {
    pub scheme: Scheme,
    pub preset: Preset,
    /// `None` = 按 scheme 自动选
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub bold_is_bright: bool,
    pub cursor_shape: String,
    pub cursor_blink: String,
    pub allow_hyperlink: bool,
    pub opacity: f32,
}

impl Default for ThemeSection {
    fn default() -> Self {
        Self {
            scheme: Scheme::Auto,
            preset: Preset::Gnome,
            foreground: None,
            background: None,
            bold_is_bright: false,
            cursor_shape: "block".into(),
            cursor_blink: "system".into(),
            allow_hyperlink: true,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellSection {
    pub command: String,
    pub login_shell: bool,
    pub term: String,
}

impl Default for ShellSection {
    fn default() -> Self {
        Self {
            command: String::new(),
            login_shell: false,
            term: "xterm-256color".into(),
        }
    }
}

impl Config {
    /// 配置 → 运行时 profile。返回的 `Vec<String>` 是给人看的警告（坏颜色、坏键位名…）
    ///
    /// `prefer_dark` 只影响 `scheme = "auto"`：由 UI 层去读 gsettings 的 `color-scheme`。
    pub fn to_profile(&self, prefer_dark: bool) -> (Profile, Vec<String>) {
        let mut warnings = Vec::new();
        let dark = match self.theme.scheme {
            Scheme::Auto => prefer_dark,
            Scheme::Light => false,
            Scheme::Dark => true,
        };

        // 颜色：用户填了就用，没填按 scheme 选 gnome-terminal 的两套默认
        let default_fg = if dark {
            [0xd0, 0xcf, 0xcc]
        } else {
            [0x17, 0x14, 0x21]
        };
        let default_bg = if dark {
            [0x17, 0x14, 0x21]
        } else {
            [0xff, 0xff, 0xff]
        };
        let foreground = parse_or(
            &self.theme.foreground,
            default_fg,
            "theme.foreground",
            &mut warnings,
        );
        let background = parse_or(
            &self.theme.background,
            default_bg,
            "theme.background",
            &mut warnings,
        );

        let palette = match self.theme.preset {
            Preset::Gnome => Palette::gnome(),
            Preset::Tango => Palette::tango(),
        };

        let cursor_shape = match self.theme.cursor_shape.to_ascii_lowercase().as_str() {
            "block" => CursorShape::Block,
            "ibeam" | "i-beam" => CursorShape::Ibeam,
            "underline" => CursorShape::Underline,
            other => {
                warnings.push(format!("theme.cursor_shape = {other:?} 不认识，用 block"));
                CursorShape::Block
            }
        };
        let cursor_blink = match self.theme.cursor_blink.to_ascii_lowercase().as_str() {
            "system" => CursorBlink::System,
            "on" => CursorBlink::On,
            "off" => CursorBlink::Off,
            other => {
                warnings.push(format!("theme.cursor_blink = {other:?} 不认识，用 system"));
                CursorBlink::System
            }
        };

        let opacity = if (0.3..=1.0).contains(&self.theme.opacity) {
            self.theme.opacity
        } else {
            warnings.push(format!(
                "theme.opacity = {} 超出 0.3–1.0，已忽略",
                self.theme.opacity
            ));
            1.0
        };

        let profile = Profile {
            font: self.font.name.clone(),
            use_system_font: self.font.use_system,
            foreground,
            background,
            bold_is_bright: self.theme.bold_is_bright,
            palette,
            scrollback_lines: self.window.scrollback_lines,
            columns: self.window.columns,
            rows: self.window.rows,
            cursor_blink,
            cursor_shape,
            allow_hyperlink: self.theme.allow_hyperlink,
            login_shell: self.shell.login_shell,
            shell: self.shell.command.clone(),
            term: self.shell.term.clone(),
            opacity,
        };

        if let Err(err) = profile.validate() {
            warnings.push(format!("profile 不合法（{err}），已退回默认值"));
            return (Profile::default(), warnings);
        }
        if let Some(warn) = profile.contrast_warning() {
            warnings.push(warn.to_string());
        }
        (profile, warnings)
    }

    /// 键位表：以内置的 gnome-terminal 默认值为底，再用配置文件覆盖
    pub fn keymap(&self) -> (Keymap, Vec<String>) {
        let mut warnings = Vec::new();
        let mut keymap = Keymap::gnome();
        for (action, keys) in &self.keys {
            match Action::from_name(action) {
                Some(action) => keymap.bind(keys, action),
                None => warnings.push(format!("keys: 不认识的动作 {action:?}")),
            }
        }
        (keymap, warnings)
    }
}

fn parse_or(value: &Option<String>, default: Rgb, field: &str, warnings: &mut Vec<String>) -> Rgb {
    match value {
        None => default,
        Some(text) => match theme::parse_color(text) {
            Some(color) => color,
            None => {
                warnings.push(format!(
                    "{field} = {text:?} 不是合法颜色，用 {}",
                    theme::format_hex(default)
                ));
                default
            }
        },
    }
}

/// 配置文件的路径
///
/// 参数显式传入（而不是直接读环境变量），这样可以在测试里构造任意组合。
pub fn config_path(xdg_config_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = xdg_config_home {
        if dir.is_absolute() {
            return Some(dir.join("mojia/terminal/config.toml"));
        }
    }
    home.map(|home| home.join(".config/mojia/terminal/config.toml"))
}

/// 从环境变量算配置路径
pub fn default_config_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    config_path(xdg.as_deref(), home.as_deref())
}

#[derive(Debug)]
pub enum LoadStatus {
    /// 文件存在且解析成功
    Loaded,
    /// 文件不存在，已写出模板
    Created,
    /// 文件存在但解析失败（**没有**被覆盖），用的是内置默认值
    Invalid(String),
}

/// 读配置；文件不存在就写一份模板
pub fn load_or_init(path: &Path) -> (Config, LoadStatus) {
    match std::fs::read_to_string(path) {
        Ok(text) => match parse(&text) {
            Ok(config) => (config, LoadStatus::Loaded),
            Err(err) => (Config::default(), LoadStatus::Invalid(err.to_string())),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let config = Config::default();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // 写不出来也不是致命错误：用内存里的默认值跑
            let status = match std::fs::write(path, DEFAULT_CONFIG) {
                Ok(()) => LoadStatus::Created,
                Err(err) => LoadStatus::Invalid(format!("写不了 {}: {err}", path.display())),
            };
            (config, status)
        }
        Err(err) => (Config::default(), LoadStatus::Invalid(err.to_string())),
    }
}

pub fn parse(text: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(text)
}

pub fn to_toml(config: &Config) -> String {
    // 序列化到已知结构不可能失败；真失败了也别把进程带崩
    toml::to_string_pretty(config).unwrap_or_default()
}

/// 原子写：先写临时文件再 rename，避免写一半留下坏配置
pub fn save(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = to_toml(config);
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_to_defaults() {
        let config = parse(DEFAULT_CONFIG).expect("模板必须能解析");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn empty_file_is_all_defaults() {
        let config = parse("").unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let config = parse(
            r#"
            [font]
            name = "Iosevka 13"
            "#,
        )
        .unwrap();
        assert_eq!(config.font.name, "Iosevka 13");
        // 没写的部分保持默认
        assert!(!config.font.use_system);
        assert_eq!(config.window.columns, 80);
        assert_eq!(config.theme.preset, Preset::Gnome);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        // 以后的版本加字段时，旧配置文件不能炸
        let config = parse(
            r#"
            [future]
            something = 1
            "#,
        )
        .unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn profile_from_config() {
        let config = Config::default();
        let (profile, warnings) = config.to_profile(true);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(profile.font, "Monospace 12");
        assert_eq!(theme::format_hex(profile.foreground), "#d0cfcc");
        assert_eq!(theme::format_hex(profile.background), "#171421");
        assert!(profile.is_dark());
        assert_eq!(profile.columns, 80);
    }

    #[test]
    fn light_scheme_swaps_colors() {
        let mut config = Config::default();
        config.theme.scheme = Scheme::Light;
        let (profile, _) = config.to_profile(true); // prefer_dark 被 scheme 覆盖
        assert_eq!(theme::format_hex(profile.foreground), "#171421");
        assert_eq!(theme::format_hex(profile.background), "#ffffff");
        assert!(!profile.is_dark());

        // auto + prefer_dark=false → 浅色
        let mut config = Config::default();
        config.theme.scheme = Scheme::Auto;
        let (profile, _) = config.to_profile(false);
        assert!(!profile.is_dark());
    }

    #[test]
    fn custom_colors_win() {
        let mut config = Config::default();
        config.theme.foreground = Some("#e0e0e0".into());
        config.theme.background = Some("rgb(20,30,40)".into());
        let (profile, warnings) = config.to_profile(true);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(theme::format_hex(profile.foreground), "#e0e0e0");
        assert_eq!(theme::format_hex(profile.background), "#141e28");
    }

    #[test]
    fn bad_values_produce_warnings_not_panics() {
        let mut config = Config::default();
        config.theme.foreground = Some("not-a-color".into());
        config.theme.cursor_shape = "blob".into();
        config.theme.cursor_blink = "maybe".into();
        config.theme.opacity = 3.0;
        let (profile, warnings) = config.to_profile(true);
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        // 坏值退回默认，但仍然是能跑的 profile
        assert_eq!(theme::format_hex(profile.foreground), "#d0cfcc");
        assert_eq!(profile.cursor_shape, CursorShape::Block);
        assert_eq!(profile.cursor_blink, CursorBlink::System);
        assert_eq!(profile.opacity, 1.0);
        assert!(profile.validate().is_ok());
    }

    #[test]
    fn invalid_column_count_falls_back_to_default_profile() {
        let mut config = Config::default();
        config.window.columns = 3;
        let (profile, warnings) = config.to_profile(true);
        assert_eq!(profile.columns, 80);
        assert!(warnings.iter().any(|w| w.contains("不合法")));
    }

    #[test]
    fn keymap_from_config() {
        let mut config = Config::default();
        config.keys.insert("copy".into(), "ctrl+insert".into());
        config.keys.insert("no-such-action".into(), "ctrl+y".into());
        let (keymap, warnings) = config.keymap();
        assert_eq!(warnings.len(), 1);
        let kp = |key: &str, ctrl: bool, shift: bool| crate::keymap::KeyPress {
            key: key.into(),
            ctrl,
            shift,
            alt: false,
            super_key: false,
        };
        assert_eq!(
            keymap.action_for(&kp("insert", true, false)),
            Some(Action::Copy)
        );
        // 没被覆盖的默认键位还在
        assert_eq!(
            keymap.action_for(&kp("t", true, true)),
            Some(Action::NewTab)
        );
    }

    #[test]
    fn preset_selection() {
        let mut config = Config::default();
        config.theme.preset = Preset::Tango;
        let (profile, _) = config.to_profile(true);
        assert_eq!(profile.palette, Palette::tango());
    }

    #[test]
    fn config_path_resolution() {
        let absolute = Path::new("/xdg");
        assert_eq!(
            config_path(Some(absolute), Some(Path::new("/home/u"))),
            Some(PathBuf::from("/xdg/mojia/terminal/config.toml"))
        );
        // 相对路径的 XDG_CONFIG_HOME 按规范忽略
        assert_eq!(
            config_path(Some(Path::new("relative")), Some(Path::new("/home/u"))),
            Some(PathBuf::from("/home/u/.config/mojia/terminal/config.toml"))
        );
        assert_eq!(config_path(None, None), None);
    }

    #[test]
    fn roundtrip_through_toml() {
        let mut config = Config::default();
        config.font.name = "Iosevka 14".into();
        config.theme.opacity = 0.9;
        config.keys.insert("new-tab".into(), "ctrl+t".into());

        let text = to_toml(&config);
        let back = parse(&text).expect("自己写出来的必须能读回来");
        assert_eq!(back, config);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("mojia-terminal-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let _ = std::fs::remove_dir_all(&dir);

        // 第一次：文件不存在 → 写模板
        let (config, status) = load_or_init(&path);
        assert!(matches!(status, LoadStatus::Created));
        assert_eq!(config, Config::default());
        assert!(path.exists());

        // 第二次：读回来
        let (config, status) = load_or_init(&path);
        assert!(matches!(status, LoadStatus::Loaded));
        assert_eq!(config, Config::default());

        // 保存改过的配置
        let mut changed = config.clone();
        changed.font.name = "Iosevka 13".into();
        save(&path, &changed).unwrap();
        let (loaded, _) = load_or_init(&path);
        assert_eq!(loaded.font.name, "Iosevka 13");

        // 坏文件不被覆盖
        std::fs::write(&path, "这不是 toml {{{").unwrap();
        let (config, status) = load_or_init(&path);
        assert!(matches!(status, LoadStatus::Invalid(_)));
        assert_eq!(config, Config::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "这不是 toml {{{");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
