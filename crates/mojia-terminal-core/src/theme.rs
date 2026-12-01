//! 颜色与 16 色调色板。
//!
//! 两套数值都是从本机 gnome-terminal 里读出来的（`docs/19-terminal-plan.md` §3.1）：
//! - [`Palette::gnome`]：GNOME 主题默认（gschema `palette` 默认值）
//! - [`Palette::tango`]：Ubuntu 多年来实际默认的 Tango 调色板（当前 profile 里的值）

/// sRGB 颜色（0–255，忽略 alpha）
pub type Rgb = [u8; 3];

/// GNOME Terminal 默认 16 色（0–7 常规，8–15 亮色）
pub const GNOME_PALETTE: [Rgb; 16] = [
    [0x17, 0x14, 0x21], // 黑
    [0xc0, 0x1c, 0x28], // 红
    [0x26, 0xa2, 0x69], // 绿
    [0xa2, 0x73, 0x4c], // 黄
    [0x12, 0x48, 0x8b], // 蓝
    [0xa3, 0x47, 0xba], // 品红
    [0x2a, 0xa1, 0xb3], // 青
    [0xd0, 0xcf, 0xcc], // 白
    [0x5e, 0x5c, 0x64], // 亮黑
    [0xf6, 0x61, 0x51], // 亮红
    [0x33, 0xda, 0x7a], // 亮绿
    [0xe9, 0xad, 0x0c], // 亮黄
    [0x2a, 0x7b, 0xde], // 亮蓝
    [0xc0, 0x61, 0xcb], // 亮品红
    [0x33, 0xc7, 0xde], // 亮青
    [0xff, 0xff, 0xff], // 亮白
];

/// Tango 调色板（gnome-terminal 在 Ubuntu 上的历史默认）
pub const TANGO_PALETTE: [Rgb; 16] = [
    [46, 52, 54],
    [204, 0, 0],
    [78, 154, 6],
    [196, 160, 0],
    [52, 101, 164],
    [117, 80, 123],
    [6, 152, 154],
    [211, 215, 207],
    [85, 87, 83],
    [239, 41, 41],
    [138, 226, 52],
    [252, 233, 79],
    [114, 159, 207],
    [173, 127, 168],
    [52, 226, 226],
    [238, 238, 236],
];

/// 16 色调色板：下标 0–7 常规、8–15 亮色（与 VTE 的 order 一致）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub colors: [Rgb; 16],
}

impl Palette {
    pub const fn new(colors: [Rgb; 16]) -> Self {
        Self { colors }
    }

    pub const fn gnome() -> Self {
        Self::new(GNOME_PALETTE)
    }

    pub const fn tango() -> Self {
        Self::new(TANGO_PALETTE)
    }

    /// 第 `i` 个常规色（0–7）
    pub fn normal(&self, i: usize) -> Option<Rgb> {
        (i < 8).then(|| self.colors[i])
    }

    /// 第 `i` 个亮色（0–7，对应调色板 8–15）
    pub fn bright(&self, i: usize) -> Option<Rgb> {
        (i < 8).then(|| self.colors[8 + i])
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::gnome()
    }
}

/// 解析颜色字符串：`#rgb` / `#rrggbb` / `#rrggbbaa` / `rgb(r,g,b)` / `rgba(r,g,b,a)`
///
/// gsettings 里的值就长这样（例如 `rgb(37,42,44)`），所以两种都得认。
pub fn parse_color(s: &str) -> Option<Rgb> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex);
    }
    let inner = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = inner.split(',').map(str::trim);
    let r = parts.next()?.parse::<u16>().ok()?;
    let g = parts.next()?.parse::<u16>().ok()?;
    let b = parts.next()?.parse::<u16>().ok()?;
    // 颜色分量最大 255；`rgba(...)` 的第 4 个分量（alpha）忽略
    if r > 255 || g > 255 || b > 255 {
        return None;
    }
    Some([r as u8, g as u8, b as u8])
}

fn parse_hex(hex: &str) -> Option<Rgb> {
    let digit = |s: &str| u8::from_str_radix(s, 16).ok();
    match hex.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, ch) in hex.char_indices() {
                let v = digit(ch.to_string().as_str())?;
                out[i] = v * 17; // 0xf -> 0xff
            }
            Some(out)
        }
        6 | 8 => {
            let mut out = [0u8; 3];
            for i in 0..3 {
                out[i] = digit(&hex[i * 2..i * 2 + 2])?;
            }
            Some(out)
        }
        _ => None,
    }
}

/// `#rrggbb`（小写），用于写回配置文件
pub fn format_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// 相对亮度（WCAG 定义，sRGB 线性化后加权）
pub fn luminance(c: Rgb) -> f64 {
    fn channel(v: u8) -> f64 {
        let v = v as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
}

/// 对比度（1.0–21.0），用于检查前景/背景是否够看清楚
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_color("#171421"), Some([0x17, 0x14, 0x21]));
        assert_eq!(parse_color("#FFF"), Some([0xff, 0xff, 0xff]));
        assert_eq!(parse_color("#f00"), Some([0xff, 0x00, 0x00]));
        assert_eq!(parse_color("#d0cfccff"), Some([0xd0, 0xcf, 0xcc]));
        // 大小写都要认
        assert_eq!(parse_color("#A2B3C4"), Some([0xa2, 0xb3, 0xc4]));
    }

    #[test]
    fn rgb_parsing() {
        // gsettings 里就是这个格式
        assert_eq!(parse_color("rgb(37,42,44)"), Some([37, 42, 44]));
        assert_eq!(parse_color("rgb(211, 215, 207)"), Some([211, 215, 207]));
        assert_eq!(parse_color("rgba(1,2,3,0.5)"), Some([1, 2, 3]));
    }

    #[test]
    fn invalid_colors_rejected() {
        assert_eq!(parse_color(""), None);
        assert_eq!(parse_color("#12"), None);
        assert_eq!(parse_color("#gg0000"), None);
        assert_eq!(parse_color("red"), None);
        assert_eq!(parse_color("rgb(300,0,0)"), None);
        assert_eq!(parse_color("rgb(1,2)"), None);
    }

    #[test]
    fn hex_roundtrip() {
        for c in GNOME_PALETTE {
            assert_eq!(parse_color(&format_hex(c)), Some(c));
        }
    }

    #[test]
    fn palette_indexing() {
        let p = Palette::gnome();
        assert_eq!(p.normal(0), Some([0x17, 0x14, 0x21]));
        assert_eq!(p.bright(7), Some([0xff, 0xff, 0xff]));
        assert_eq!(p.normal(8), None);
        assert_eq!(p.bright(8), None);
    }

    #[test]
    fn gnome_defaults_are_readable() {
        // 默认前景 #d0cfcc / 背景 #171421：对比度应该远高于 4.5（WCAG AA）
        let ratio = contrast_ratio([0xd0, 0xcf, 0xcc], [0x17, 0x14, 0x21]);
        assert!(ratio > 7.0, "对比度只有 {ratio}");
    }

    #[test]
    fn luminance_bounds() {
        assert!((luminance([0, 0, 0]) - 0.0).abs() < 1e-9);
        assert!((luminance([255, 255, 255]) - 1.0).abs() < 1e-9);
        assert!((contrast_ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 1e-6);
    }
}
