//! 显示器：从 **sysfs** 只读地枚举输出（`/sys/class/drm/*`）。
//!
//! 为什么是 sysfs 而不是 DRM ioctl：sysfs 里的 `status` / `modes` / `edid` / `dpms`
//! 普通用户就能读，**不需要 DRM master**，所以合成器还没做 DRM 后端时也能给设置面板
//! 提供真实数据，而且完全不会打扰已经在跑的图形会话（Xorg / 宿主合成器）。
//!
//! 能读到什么、读不到什么（诚实边界）：
//! * `status` / `enabled` / `dpms` —— 连接器状态；
//! * `modes` —— 内核报告的**分辨率**列表，**没有刷新率**（同一分辨率会在列表里重复出现，
//!   每一行对应一个刷新率，但 sysfs 不说是多少）；
//! * `edid` —— 显示器身份（厂商/型号/序列号/生产周）+ 详细时序里**有**刷新率。
//!
//! 所以刷新率只能从 EDID 侧算：把 sysfs 的分辨率和 EDID 的详细时序对起来，
//! 对不上的就老实显示"刷新率未知"。改分辨率则需要合成器接管输出（DRM 后端 +
//! output-management），不在这一层。

use std::path::{Path, PathBuf};

/// sysfs 里 DRM 的根。
pub const SYSFS_DRM: &str = "/sys/class/drm";

/// 连接器的连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected,
    Disconnected,
    Unknown,
}

impl Status {
    pub fn zh(self) -> &'static str {
        match self {
            Self::Connected => "已连接",
            Self::Disconnected => "未连接",
            Self::Unknown => "未知",
        }
    }

    pub fn is_connected(self) -> bool {
        self == Self::Connected
    }
}

/// 一个分辨率（可能带刷新率）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// 只有能从 EDID 对上时才有
    pub refresh: Option<f32>,
}

impl Mode {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, refresh: None }
    }

    pub fn pixels(self) -> u32 {
        self.width * self.height
    }

    /// `1920x1080` 或 `1920x1080@60`
    pub fn label(self) -> String {
        match self.refresh {
            Some(refresh) => format!("{}x{}@{:.0}", self.width, self.height, refresh),
            None => format!("{}x{}", self.width, self.height),
        }
    }

    /// 常用的名字（4K/1440p…），认不出就不加标签。
    pub fn nickname(self) -> Option<&'static str> {
        match (self.width, self.height) {
            (3840, 2160) => Some("4K"),
            (2560, 1440) => Some("1440p"),
            (1920, 1080) => Some("1080p"),
            (1280, 720) => Some("720p"),
            _ => None,
        }
    }
}

/// EDID 里我们关心的字段（128 字节基础块）。
#[derive(Debug, Clone, PartialEq)]
pub struct Edid {
    /// 三个字母的厂商码（PNP ID），例如 `AOC`
    pub manufacturer: String,
    pub product: u16,
    pub serial: u32,
    /// 生产周（1–53）：很多显示器写 0，那就只有年份
    pub week: Option<u8>,
    pub year: Option<u16>,
    /// 描述符 0xFC 里的型号名（`U27U2G6R4B`）
    pub name: Option<String>,
    /// 描述符 0xFF 里的序列号字符串
    pub serial_text: Option<String>,
    /// 物理尺寸（厘米），两个都是 0 表示没写
    pub size_cm: Option<(u32, u32)>,
    /// 详细时序（DTD）里的模式，按 EDID 里的顺序（第一个通常是首选模式）
    pub detailed: Vec<Mode>,
    /// 标准时序（8 组）里的模式
    pub standard: Vec<Mode>,
    /// EDID 的"established timings"位图里的模式（都是固定的 VESA 标准值）
    pub established: Vec<Mode>,
}

impl Edid {
    /// 显示用的名字：型号名优先，其次厂商+产品号。
    pub fn display_name(&self) -> String {
        match &self.name {
            Some(name) if !name.is_empty() => name.clone(),
            _ => format!("{} {:04X}", self.manufacturer, self.product),
        }
    }

    /// 这台显示器在某个分辨率下报告过的刷新率（去重、降序）。
    pub fn refresh_rates(&self, width: u32, height: u32) -> Vec<f32> {
        let mut rates: Vec<f32> = self
            .detailed
            .iter()
            .chain(self.standard.iter())
            .chain(self.established.iter())
            .filter(|mode| mode.width == width && mode.height == height)
            .filter_map(|mode| mode.refresh)
            .collect();
        rates.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        rates.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        rates
    }

    /// 首选模式（EDID 的第一条详细时序）。
    pub fn preferred(&self) -> Option<Mode> {
        self.detailed.first().copied()
    }
}

/// 一个输出（连接器）。
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    /// 显卡目录名，例如 `card1`
    pub card: String,
    /// 连接器名，例如 `HDMI-A-1`
    pub connector: String,
    pub status: Status,
    /// sysfs 的 `enabled`：内核是否在用这个连接器点亮输出。
    ///
    /// 注意：Xorg / 宿主合成器接管时这里常常是 `disabled`——它反映的是内核自己的
    /// 使用状态，不代表"屏幕上没画面"。
    pub enabled: bool,
    /// `On` / `Off` / `Unknown`
    pub dpms: Option<String>,
    /// sysfs 报告的**去重后**分辨率，按像素数降序。
    pub modes: Vec<Mode>,
    pub edid: Option<Edid>,
    pub path: PathBuf,
}

impl Output {
    /// 一行标题：显示器型号（没 EDID 就退回连接器名）。
    pub fn title(&self) -> String {
        match &self.edid {
            Some(edid) => edid.display_name(),
            None => self.connector.clone(),
        }
    }

    /// 副标题：连接器 + 状态 + 厂商/年份。
    pub fn subtitle(&self) -> String {
        let mut parts = vec![self.connector.clone(), self.status.zh().to_string()];
        if let Some(edid) = &self.edid {
            if !edid.manufacturer.is_empty() && edid.name.is_some() {
                parts.push(edid.manufacturer.clone());
            }
            if let Some(year) = edid.year {
                parts.push(format!("{year} 年"));
            }
            if let Some((w, h)) = edid.size_cm {
                parts.push(format!("{w}×{h} cm"));
            }
        }
        parts.join(" · ")
    }

    /// 这个输出能用的模式（已经把 EDID 的刷新率补上），按像素数降序。
    pub fn modes_with_refresh(&self) -> Vec<Mode> {
        let Some(edid) = &self.edid else { return self.modes.clone() };
        self.modes
            .iter()
            .map(|mode| Mode {
                width: mode.width,
                height: mode.height,
                refresh: edid.refresh_rates(mode.width, mode.height).first().copied(),
            })
            .collect()
    }
}

// ---- 读取 ----------------------------------------------------------------

/// 枚举 sysfs 里的所有输出（连接器和未连接的都返回；UI 自己决定怎么显示）。
pub fn outputs() -> Vec<Output> {
    outputs_in(Path::new(SYSFS_DRM))
}

/// 和 [`outputs`] 一样，但根目录可指定（测试用假的 sysfs 树）。
pub fn outputs_in(root: &Path) -> Vec<Output> {
    let Ok(entries) = std::fs::read_dir(root) else {
        tracing::debug!(root = %root.display(), "读不到 DRM sysfs");
        return Vec::new();
    };

    let mut outputs: Vec<Output> = entries
        .flatten()
        .filter_map(|entry| read_output(&entry.path()))
        .collect();
    // 已连接的排前面，其次按名字（HDMI/DP/eDP 自然排序）
    outputs.sort_by(|a, b| {
        b.status
            .is_connected()
            .cmp(&a.status.is_connected())
            .then_with(|| a.connector.cmp(&b.connector))
    });
    outputs
}

fn read_output(path: &Path) -> Option<Output> {
    let name = path.file_name()?.to_str()?;
    // 只要 `<card>-<连接器>` 这种目录；`card1` / `renderD128` / `version` 都不是
    let (card, connector) = name.split_once('-')?;
    if !card.starts_with("card") || connector.is_empty() {
        return None;
    }
    let status = read_text(path, "status").map(|text| parse_status(&text))?;
    let enabled = read_text(path, "enabled")
        .map(|text| text.trim() == "enabled")
        .unwrap_or(false);
    let dpms = read_text(path, "dpms").map(|text| text.trim().to_string());
    let modes = read_text(path, "modes").map(|text| parse_modes(&text)).unwrap_or_default();
    let edid = std::fs::read(path.join("edid"))
        .ok()
        .and_then(|bytes| parse_edid(&bytes));

    Some(Output {
        card: card.to_string(),
        connector: connector.to_string(),
        status,
        enabled,
        dpms,
        modes,
        edid,
        path: path.to_path_buf(),
    })
}

fn read_text(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok()
}

// ---- 解析（纯函数，全部有测试）-------------------------------------------

/// `connected` / `disconnected` / `unknown`
pub fn parse_status(text: &str) -> Status {
    match text.trim() {
        "connected" => Status::Connected,
        "disconnected" => Status::Disconnected,
        _ => Status::Unknown,
    }
}

/// `modes` 文件：每行一个 `宽x高`。同一分辨率会出现多次（不同刷新率），
/// 这里**去重**并按像素数降序——刷新率由 EDID 补。
pub fn parse_modes(text: &str) -> Vec<Mode> {
    let mut modes: Vec<Mode> = text
        .lines()
        .filter_map(|line| {
            let (width, height) = line.trim().split_once('x')?;
            let width: u32 = width.parse().ok()?;
            let height: u32 = height.parse().ok()?;
            (width > 0 && height > 0).then_some(Mode::new(width, height))
        })
        .collect();
    modes.sort_by(|a, b| b.pixels().cmp(&a.pixels()).then_with(|| a.width.cmp(&b.width)));
    modes.dedup_by(|a, b| a.width == b.width && a.height == b.height);
    modes
}

/// 解析 128 字节基础 EDID。扩展块（音频/HDR）不看。
pub fn parse_edid(bytes: &[u8]) -> Option<Edid> {
    if bytes.len() < 128 || !bytes.starts_with(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]) {
        return None;
    }

    let manufacturer = pnp_id(u16::from_be_bytes([bytes[8], bytes[9]]));
    let product = u16::from_le_bytes([bytes[10], bytes[11]]);
    let serial = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let week = (bytes[16] != 0).then_some(bytes[16]);
    let year = (bytes[17] != 0).then(|| 1990 + u16::from(bytes[17]));
    // 21/22 是厘米；0 表示没写（有些显示器只写比例）
    let size_cm = match (bytes[21], bytes[22]) {
        (0, _) | (_, 0) => None,
        (w, h) => Some((u32::from(w), u32::from(h))),
    };

    let mut name = None;
    let mut serial_text = None;
    let mut detailed = Vec::new();
    for index in 0..4 {
        let offset = 54 + index * 18;
        let descriptor = &bytes[offset..offset + 18];
        if descriptor[0] == 0 && descriptor[1] == 0 {
            // 显示器描述符（tag + 13 字节文本）
            match descriptor[3] {
                0xfc => name = Some(text_field(&descriptor[5..18])),
                0xff => serial_text = Some(text_field(&descriptor[5..18])),
                _ => {}
            }
        } else if let Some(mode) = parse_detailed_timing(descriptor) {
            detailed.push(mode);
        }
    }

    let standard = parse_standard_timings(&bytes[38..54]);
    let established = parse_established_timings(&bytes[35..38]);

    Some(Edid {
        manufacturer,
        product,
        serial,
        week,
        year,
        name: name.filter(|name| !name.is_empty()),
        serial_text: serial_text.filter(|text| !text.is_empty()),
        size_cm,
        detailed,
        standard,
        established,
    })
}

/// PNP ID：`05 e3` → `AOC`。3 个 5 位字母，各加 `'A' - 1`。
fn pnp_id(raw: u16) -> String {
    let letters: Vec<char> = [(raw >> 10) & 0x1f, (raw >> 5) & 0x1f, raw & 0x1f]
        .iter()
        .map(|value| char::from(b'A' + (*value as u8).saturating_sub(1)))
        .collect();
    if raw == 0 {
        return String::new(); // 全 0 是无效厂商码
    }
    letters.into_iter().collect()
}

/// 描述符里的 13 字节文本（以 0x0A 结尾，后面补空格）。
fn text_field(bytes: &[u8]) -> String {
    let text: String = bytes
        .iter()
        .take_while(|byte| **byte != 0x0a && **byte != 0)
        .map(|byte| char::from(*byte))
        .collect();
    text.trim().to_string()
}

/// 18 字节详细时序 → 分辨率 + 刷新率。
fn parse_detailed_timing(d: &[u8]) -> Option<Mode> {
    let clock_10khz = u32::from(u16::from_le_bytes([d[0], d[1]]));
    if clock_10khz == 0 {
        return None; // 监视器描述符，不是时序
    }
    let h_active = u32::from(d[2]) | (u32::from(d[4] & 0xf0) << 4);
    let h_blank = u32::from(d[3]) | (u32::from(d[4] & 0x0f) << 8);
    let v_active = u32::from(d[5]) | (u32::from(d[7] & 0xf0) << 4);
    let v_blank = u32::from(d[6]) | (u32::from(d[7] & 0x0f) << 8);
    if h_active == 0 || v_active == 0 {
        return None;
    }
    let h_total = h_active + h_blank;
    let v_total = v_active + v_blank;
    let refresh = if h_total > 0 && v_total > 0 {
        let pixels_per_second = f64::from(clock_10khz) * 10_000.0;
        Some((pixels_per_second / f64::from(h_total * v_total)) as f32)
    } else {
        None
    };
    Some(Mode { width: h_active, height: v_active, refresh })
}

/// EDID 的 established timings 位图（byte 35–37）。值都是固定的，不用算宽高比。
const ESTABLISHED: [(usize, u8, u32, u32, f32); 17] = [
    // (字节下标, 位, 宽, 高, 刷新率)
    (0, 7, 720, 400, 70.0),
    (0, 6, 720, 400, 88.0),
    (0, 5, 640, 400, 70.0),
    (0, 4, 640, 480, 60.0),
    (0, 3, 640, 480, 67.0),
    (0, 2, 640, 480, 72.0),
    (0, 1, 640, 480, 75.0),
    (0, 0, 800, 600, 56.0),
    (1, 7, 800, 600, 60.0),
    (1, 6, 800, 600, 72.0),
    (1, 5, 800, 600, 75.0),
    (1, 4, 832, 624, 75.0),
    (1, 3, 1024, 768, 87.0),
    (1, 2, 1024, 768, 60.0),
    (1, 1, 1024, 768, 70.0),
    (1, 0, 1024, 768, 75.0),
    (2, 7, 1280, 1024, 75.0),
];

fn parse_established_timings(bytes: &[u8]) -> Vec<Mode> {
    ESTABLISHED
        .iter()
        .filter(|(index, bit, ..)| bytes.get(*index).is_some_and(|byte| byte & (1 << bit) != 0))
        .map(|(_, _, width, height, refresh)| Mode {
            width: *width,
            height: *height,
            refresh: Some(*refresh),
        })
        .collect()
}

/// 8 组标准时序：`(b0+31)*8` 宽，宽高比看 b1 的高两位，刷新率 `(b1 & 0x3f) + 60`。
fn parse_standard_timings(bytes: &[u8]) -> Vec<Mode> {
    bytes
        .chunks_exact(2)
        .filter(|pair| pair[0] != 0x01 && pair[1] != 0x01)
        .filter_map(|pair| {
            let width = (u32::from(pair[0]) + 31) * 8;
            let aspect = pair[1] >> 6;
            let height = match aspect {
                0b00 => width * 10 / 16, // 16:10
                0b01 => width * 3 / 4,   // 4:3
                0b10 => width * 9 / 16,  // 16:9
                _ => width * 9 / 16,
            };
            let refresh = f32::from(pair[1] & 0x3f) + 60.0;
            (width > 0 && height > 0).then_some(Mode {
                width,
                height,
                refresh: Some(refresh),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本机真实 EDID（AOC U27U2G6R4B，HDMI-A-1），256 字节（含扩展块）。
    const REAL_EDID: &str = "00ffffffffffff0005e30227e308000029210103803c22782e8a95a6564da2260f5054bfef00d1c0b300950081808140\
81c0010101014dd000a0f0703e803040350055502100001a000000ff0041535550413941303032323735000000fc0055\
3237553247365234420a2020000000fd00283c1e8c3c000a2020202020200162020347f14c9004031f1301125d5e5f60\
6123090707830100006d030c001000383c20006001020367d85dc401788003e305e301e30f000ce6060701636300681a\
00000101283ce6a36600a0f0701f803020350055502100001a565e00a0a0a029503020350055502100001e4d6c80a070\
703e8030203a0055502100001a00006a";

    fn real_edid_bytes() -> Vec<u8> {
        (0..REAL_EDID.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&REAL_EDID[index..index + 2], 16).expect("十六进制"))
            .collect()
    }

    #[test]
    fn parses_the_real_monitor() {
        let edid = parse_edid(&real_edid_bytes()).expect("真实 EDID 要能解析");
        assert_eq!(edid.manufacturer, "AOC");
        assert_eq!(edid.name.as_deref(), Some("U27U2G6R4B"));
        assert_eq!(edid.product, 0x2702);
        assert_eq!(edid.serial, 0x08e3);
        assert_eq!(edid.serial_text.as_deref(), Some("ASUPA9A002275"));
        assert_eq!(edid.week, Some(41));
        assert_eq!(edid.year, Some(2023));
        // 60×34 cm（27" 显示器，对角线约 27.7"）
        assert_eq!(edid.size_cm, Some((60, 34)));

        let preferred = edid.preferred().expect("要有一条首选模式");
        assert_eq!((preferred.width, preferred.height), (3840, 2160));
        let refresh = preferred.refresh.expect("详细时序要算出刷新率");
        assert!((refresh - 60.0).abs() < 0.5, "首选模式应该约 60Hz，实际 {refresh}");

        // 1080p 只在标准时序里（60Hz），没在 DTD 里
        assert_eq!(edid.refresh_rates(1920, 1080), vec![60.0]);
        // established 位图里 1024x768 有 87/75/70/60 四档（降序返回，UI 取第一个）
        assert_eq!(edid.refresh_rates(1024, 768), vec![87.0, 75.0, 70.0, 60.0]);
        // 而 1280x1024 这块屏的 EDID 里**确实没有**（只在 CEA 扩展块里），
        // 所以老实返回空 = UI 显示"刷新率未知"，不猜。
        assert!(edid.refresh_rates(1280, 1024).is_empty());
    }

    #[test]
    fn rejects_broken_edid() {
        assert_eq!(parse_edid(&[]), None);
        assert_eq!(parse_edid(&[0u8; 128]), None, "头不对");
        let mut truncated = real_edid_bytes();
        truncated.truncate(64);
        assert_eq!(parse_edid(&truncated), None, "不够 128 字节");
    }

    #[test]
    fn pnp_ids_decode_to_letters() {
        assert_eq!(pnp_id(0x05e3), "AOC");
        assert_eq!(pnp_id(0x10ac), "DEL");
        assert_eq!(pnp_id(0), "", "全 0 是无效厂商码");
    }

    #[test]
    fn modes_are_deduped_and_sorted() {
        // 真机输出就是这种：同一分辨率重复出现（不同刷新率）
        let text = "3840x2160\n3840x2160\n1920x1080\n2560x1440\n1920x1080\n640x480\n";
        let modes = parse_modes(text);
        assert_eq!(modes.len(), 4, "刷新率不同的重复项要去掉：{modes:?}");
        assert_eq!(modes[0], Mode::new(3840, 2160));
        assert_eq!(modes[1], Mode::new(2560, 1440));
        assert_eq!(modes[2], Mode::new(1920, 1080));
        assert_eq!(modes[3], Mode::new(640, 480));
    }

    #[test]
    fn modes_ignore_garbage_lines() {
        assert!(parse_modes("").is_empty());
        assert!(parse_modes("nonsense\n0x0\n-1x2\n").is_empty());
    }

    #[test]
    fn status_parsing() {
        assert_eq!(parse_status("connected\n"), Status::Connected);
        assert_eq!(parse_status("disconnected"), Status::Disconnected);
        assert_eq!(parse_status("garbage"), Status::Unknown);
    }

    #[test]
    fn mode_labels_and_nicknames() {
        let mut mode = Mode::new(3840, 2160);
        assert_eq!(mode.label(), "3840x2160");
        assert_eq!(mode.nickname(), Some("4K"));
        mode.refresh = Some(59.94);
        assert_eq!(mode.label(), "3840x2160@60");
    }

    /// 用假的 sysfs 树验证枚举：只认 `<card>-<连接器>` 目录，别的目录要跳过。
    #[test]
    fn enumerates_a_fake_sysfs_tree() {
        let root = std::env::temp_dir().join(format!("mojia-display-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hdmi = root.join("card1-HDMI-A-1");
        let dp = root.join("card1-DP-1");
        let card = root.join("card1");
        std::fs::create_dir_all(&hdmi).unwrap();
        std::fs::create_dir_all(&dp).unwrap();
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(card.join("status"), "connected").unwrap(); // 显卡目录没有 status，不该被当输出
        std::fs::write(hdmi.join("status"), "connected\n").unwrap();
        std::fs::write(hdmi.join("enabled"), "disabled\n").unwrap();
        std::fs::write(hdmi.join("dpms"), "Off\n").unwrap();
        std::fs::write(hdmi.join("modes"), "3840x2160\n3840x2160\n1920x1080\n").unwrap();
        std::fs::write(hdmi.join("edid"), real_edid_bytes()).unwrap();
        std::fs::write(dp.join("status"), "disconnected\n").unwrap();
        std::fs::write(dp.join("modes"), "").unwrap();

        let outputs = outputs_in(&root);
        assert_eq!(outputs.len(), 2, "两个连接器，`card1` 目录要跳过");
        assert_eq!(outputs[0].connector, "HDMI-A-1", "已连接的排前面");
        assert_eq!(outputs[0].card, "card1");
        assert!(outputs[0].status.is_connected());
        assert!(!outputs[0].enabled);
        assert_eq!(outputs[0].dpms.as_deref(), Some("Off"));
        assert_eq!(outputs[0].title(), "U27U2G6R4B");
        assert!(outputs[0].subtitle().contains("已连接"));
        assert!(outputs[0].subtitle().contains("2023 年"));
        assert_eq!(outputs[0].modes.len(), 2);

        // EDID 的刷新率要补到分辨率上
        let modes = outputs[0].modes_with_refresh();
        assert_eq!(modes[0].label(), "3840x2160@60");
        assert_eq!(modes[1].label(), "1920x1080@60");

        assert_eq!(outputs[1].status, Status::Disconnected);
        assert_eq!(outputs[1].title(), "DP-1", "没 EDID 就退回连接器名");
        assert!(outputs[1].modes.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_sysfs_root_is_empty_not_a_panic() {
        assert!(outputs_in(Path::new("/nonexistent-mojia-display")).is_empty());
    }
}

