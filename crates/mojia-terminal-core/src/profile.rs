//! 一个「配置文件」的全部内容。
//!
//! T0 只提供默认值与校验（还不会读写文件，持久化在 T2）；
//! 但形状先按最终形态定好，免得后面改字段名。

use crate::theme::{self, Palette, Rgb};

/// 光标闪烁三档（对应 VTE 的 system/on/off）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorBlink {
    /// 跟随系统（`org.gnome.desktop.interface cursor-blink`）
    #[default]
    System,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Ibeam,
    Underline,
}

/// 一个 profile（gnome-terminal 里也叫「配置文件」）
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// Pango 字体串，例如 `Monospace 12`
    pub font: String,
    /// true 时改用系统的等宽字体（读 gsettings，见 UI 层）
    pub use_system_font: bool,
    pub foreground: Rgb,
    pub background: Rgb,
    /// 粗体是否用亮色（gnome-terminal 默认关）
    pub bold_is_bright: bool,
    pub palette: Palette,
    /// 回看行数，**0 表示无限**
    pub scrollback_lines: u32,
    pub columns: u32,
    pub rows: u32,
    pub cursor_blink: CursorBlink,
    pub cursor_shape: CursorShape,
    /// 允许 OSC 8 超链接（`Ctrl+点击` 需要）
    pub allow_hyperlink: bool,
    /// `argv[0]` 加前缀 `-`（走 G_SPAWN_FILE_AND_ARGV_ZERO）
    pub login_shell: bool,
    /// 空 = 自动（读 `$SHELL`，再退到 `/bin/sh`）
    pub shell: String,
    pub term: String,
    /// 0.0–1.0，仅在支持 alpha 的合成器上生效
    pub opacity: f32,
}

impl Default for Profile {
    /// gnome-terminal「GNOME」默认 profile 的数值
    fn default() -> Self {
        Self {
            font: "Monospace 12".to_string(),
            use_system_font: false,
            foreground: [0xd0, 0xcf, 0xcc],
            background: [0x17, 0x14, 0x21],
            bold_is_bright: false,
            palette: Palette::gnome(),
            scrollback_lines: 10_000,
            columns: 80,
            rows: 24,
            cursor_blink: CursorBlink::System,
            cursor_shape: CursorShape::Block,
            allow_hyperlink: true,
            login_shell: false,
            shell: String::new(),
            term: "xterm-256color".to_string(),
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    ColumnsOutOfRange(u32),
    RowsOutOfRange(u32),
    EmptyTerm,
    OpacityOutOfRange,
    /// 前景/背景对比度过低（W3C AA 要求 4.5:1）
    LowContrast(u32),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ColumnsOutOfRange(v) => write!(f, "列数 {v} 超出 16–511"),
            Self::RowsOutOfRange(v) => write!(f, "行数 {v} 超出 4–511"),
            Self::EmptyTerm => write!(f, "TERM 不能为空"),
            Self::OpacityOutOfRange => write!(f, "opacity 应在 0.0–1.0"),
            Self::LowContrast(r) => write!(f, "前景/背景对比度过低（{r}:1，建议 ≥ 4.5:1）"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl Profile {
    /// VTE 要的滚动行数：`-1` = 无限
    pub fn vte_scrollback(&self) -> i64 {
        if self.scrollback_lines == 0 {
            -1
        } else {
            self.scrollback_lines as i64
        }
    }

    /// 实际使用的字体：`use_system_font` 时优先系统值
    pub fn effective_font<'a>(&'a self, system: Option<&'a str>) -> &'a str {
        if self.use_system_font {
            system.unwrap_or(&self.font)
        } else {
            &self.font
        }
    }

    /// 深色背景？（浅色主题时 UI 要把窗口边框等跟着改）
    pub fn is_dark(&self) -> bool {
        theme::luminance(self.background) < 0.5
    }

    pub fn contrast(&self) -> f64 {
        theme::contrast_ratio(self.foreground, self.background)
    }

    /// gnome-terminal 的取值区间（gschema 里是 16–511 / 4–511）
    pub fn validate(&self) -> Result<(), ProfileError> {
        if !(16..=511).contains(&self.columns) {
            return Err(ProfileError::ColumnsOutOfRange(self.columns));
        }
        if !(4..=511).contains(&self.rows) {
            return Err(ProfileError::RowsOutOfRange(self.rows));
        }
        if self.term.trim().is_empty() {
            return Err(ProfileError::EmptyTerm);
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(ProfileError::OpacityOutOfRange);
        }
        Ok(())
    }

    /// 宽松校验：对比度不够只当成警告，不阻止启动
    pub fn contrast_warning(&self) -> Option<ProfileError> {
        let ratio = self.contrast();
        (ratio < 4.5).then_some(ProfileError::LowContrast(ratio.round() as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_gnome_terminal() {
        let p = Profile::default();
        // 这些数值来自本机 gnome-terminal 的 gschema / 当前 profile
        assert_eq!(p.font, "Monospace 12");
        assert_eq!(theme::format_hex(p.foreground), "#d0cfcc");
        assert_eq!(theme::format_hex(p.background), "#171421");
        assert_eq!(p.scrollback_lines, 10_000);
        assert_eq!((p.columns, p.rows), (80, 24));
        assert!(!p.bold_is_bright);
        assert!(p.allow_hyperlink);
        assert_eq!(p.term, "xterm-256color");
        assert!(p.is_dark());
    }

    #[test]
    fn default_profile_is_valid() {
        assert_eq!(Profile::default().validate(), Ok(()));
        assert_eq!(Profile::default().contrast_warning(), None);
    }

    #[test]
    fn scrollback_zero_means_unlimited() {
        let p = Profile::default();
        assert_eq!(p.vte_scrollback(), 10_000);
        let p = Profile {
            scrollback_lines: 0,
            ..Default::default()
        };
        assert_eq!(p.vte_scrollback(), -1);
    }

    #[test]
    fn validation_bounds() {
        let p = Profile {
            columns: 15,
            ..Default::default()
        };
        assert_eq!(p.validate(), Err(ProfileError::ColumnsOutOfRange(15)));

        let p = Profile {
            rows: 3,
            ..Default::default()
        };
        assert_eq!(p.validate(), Err(ProfileError::RowsOutOfRange(3)));

        let p = Profile {
            term: "  ".into(),
            ..Default::default()
        };
        assert_eq!(p.validate(), Err(ProfileError::EmptyTerm));

        let p = Profile {
            opacity: 1.5,
            ..Default::default()
        };
        assert_eq!(p.validate(), Err(ProfileError::OpacityOutOfRange));
    }

    #[test]
    fn system_font_fallback() {
        let p = Profile::default();
        assert_eq!(
            p.effective_font(Some("Ubuntu Sans Mono 13")),
            "Monospace 12"
        );
        let p = Profile {
            use_system_font: true,
            ..Default::default()
        };
        assert_eq!(
            p.effective_font(Some("Ubuntu Sans Mono 13")),
            "Ubuntu Sans Mono 13"
        );
        // 系统读不到时退回自己的值
        assert_eq!(p.effective_font(None), "Monospace 12");
    }

    #[test]
    fn low_contrast_is_reported() {
        let p = Profile {
            foreground: [0x20, 0x20, 0x20],
            ..Default::default()
        };
        assert!(matches!(
            p.contrast_warning(),
            Some(ProfileError::LowContrast(_))
        ));
    }
}
