//! hex 视图的全部算术与读取（`docs/26` §6）。
//!
//! 这里**不碰控件**：只回答四件事——一共多少行、第 n 行对应哪个偏移、
//! 这一行的文本长什么样、以及按块把文件字节读出来。
//! UI 层拿 `gio::ListModel` 把它们贴到 `GtkListView` 上（T3）。
//!
//! 为什么按块读而不是 mmap：mmap 省事，但文件被外部 `truncate` 之后访问是
//! SIGBUS（进程直接死，连 panic 都来不及）。这里的缓存只有几十行，还能单测。

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// 每行字节数：惯例值，两组 8 字节便于肉眼对齐。
pub const BYTES_PER_ROW: usize = 16;

/// 一块多大（1 MiB）。块大小必须是 [`BYTES_PER_ROW`] 的整数倍，否则一行会跨块。
pub const DEFAULT_BLOCK_BYTES: usize = 1 << 20;

/// 常驻内存最多留几块（4 块 ≈ 4 MiB 字节 + 列表本身）。
pub const CACHED_BLOCKS: usize = 4;

/// 偏移列的宽度：4 GiB 以内用 8 位十六进制（与 `hexdump -C` 一致），更大用 16 位。
///
/// 宽度按**整个文件**算，这样列表里每一行都能对齐。
pub const fn offset_width(len: u64) -> usize {
    if len > u32::MAX as u64 {
        16
    } else {
        8
    }
}

/// 一共多少行（空文件是 0 行）。
pub const fn total_rows(len: u64) -> u64 {
    len.div_ceil(BYTES_PER_ROW as u64)
}

/// 第 `row` 行的起始字节偏移。
pub const fn row_offset(row: u64) -> u64 {
    row * BYTES_PER_ROW as u64
}

/// 某个字节偏移落在第几行。
pub const fn row_of_offset(offset: u64) -> u64 {
    offset / BYTES_PER_ROW as u64
}

/// 格式化一行。
///
/// 形如（`width = 8`）：
///
/// ```text
/// 00000000  48 65 6c 6c 6f 20 57 6f  72 6c 64 0a 7e e4 bd a0  |Hello World.~.. |
/// ```
///
/// - 缺失的字节（最后一行不足 16 个）用空格补齐，**ASCII 列始终对齐**；
/// - 非可打印字节（不在 `0x20..=0x7e`）显示 `.`；
/// - 两组之间多一个空格。
pub fn row_text(width: usize, offset: u64, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(width + 2 + BYTES_PER_ROW * 3 + 1 + BYTES_PER_ROW + 2);
    out.push_str(&format!("{offset:0width$x}"));
    out.push_str("  ");

    for index in 0..BYTES_PER_ROW {
        if index == BYTES_PER_ROW / 2 {
            out.push(' ');
        }
        match bytes.get(index) {
            Some(byte) => {
                out.push(hex_digit(byte >> 4));
                out.push(hex_digit(byte & 0x0f));
            }
            None => out.push_str("  "),
        }
        out.push(' ');
    }
    // 与 hexdump -C 一致：十六进制区固定宽度，最后一个字节后仍多留一格，
    // 这样 '|' 的位置不随行长变化
    out.push(' ');

    out.push('|');
    for index in 0..BYTES_PER_ROW {
        out.push(match bytes.get(index) {
            Some(&byte) if (0x20..=0x7e).contains(&byte) => byte as char,
            Some(_) => '.',
            None => ' ',
        });
    }
    out.push('|');
    out
}

const fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'a' + nibble - 10) as char,
    }
}

/// 一个只读文件的分块读取器：只保留最近 [`CACHED_BLOCKS`] 块。
pub struct Chunks {
    file: File,
    len: u64,
    block_bytes: usize,
    cache: VecDeque<(u64, Vec<u8>)>,
    capacity: usize,
    disk_reads: u64,
}

impl Chunks {
    /// 打开一个文件（只读）。
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self::with_block(
            file,
            len,
            DEFAULT_BLOCK_BYTES,
            CACHED_BLOCKS,
        ))
    }

    /// 显式指定块大小与缓存块数（测试与将来的"网络文件"用）。
    ///
    /// 块大小会被**向上取整到** [`BYTES_PER_ROW`] 的整数倍：否则一行可能跨块，
    /// 取字节就得拼两个块，收益全无、bug 全来。
    pub fn with_block(file: File, len: u64, block_bytes: usize, capacity: usize) -> Self {
        let rows_per_block = block_bytes.div_ceil(BYTES_PER_ROW).max(1);
        Self {
            file,
            len,
            block_bytes: rows_per_block * BYTES_PER_ROW,
            cache: VecDeque::new(),
            capacity: capacity.max(1),
            disk_reads: 0,
        }
    }

    pub const fn len(&self) -> u64 {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 总行数。
    pub const fn rows(&self) -> u64 {
        total_rows(self.len)
    }

    /// 实际读盘次数（测试用：命中缓存时不该增加）。
    pub const fn disk_reads(&self) -> u64 {
        self.disk_reads
    }

    /// 第 `row` 行的原始字节（最后一行的长度可能不足 [`BYTES_PER_ROW`]）。
    ///
    /// 越界返回空切片，不报错——列表被要求多画一行时应该画空白，而不是炸掉。
    pub fn row(&mut self, row: u64) -> io::Result<&[u8]> {
        let start = row_offset(row);
        if start >= self.len {
            return Ok(&[]);
        }
        let block = start / self.block_bytes as u64;
        self.load_block(block)?;
        let index = self
            .cache
            .iter()
            .position(|(cached, _)| *cached == block)
            .expect("刚读进来的块必然在缓存里");
        let data = &self.cache[index].1;
        let within = (start % self.block_bytes as u64) as usize;
        let remaining = (self.len - start) as usize;
        let end = (within + BYTES_PER_ROW)
            .min(data.len())
            .min(within + remaining);
        Ok(&data[within..end])
    }

    /// 第 `row` 行的格式化文本（宽度按整个文件算）。
    pub fn row_text(&mut self, row: u64) -> io::Result<String> {
        let offset = row_offset(row);
        let width = offset_width(self.len);
        let bytes = self.row(row)?.to_vec();
        Ok(row_text(width, offset, &bytes))
    }

    /// 把块读进缓存（命中则提到最近使用）。
    fn load_block(&mut self, block: u64) -> io::Result<()> {
        if let Some(index) = self.cache.iter().position(|(cached, _)| *cached == block) {
            if let Some(entry) = self.cache.remove(index) {
                self.cache.push_back(entry);
            }
            return Ok(());
        }

        let start = block * self.block_bytes as u64;
        let want = ((self.len - start) as usize).min(self.block_bytes);
        let mut buffer = vec![0u8; want];
        read_exact_at(&self.file, &mut buffer, start)?;
        self.disk_reads += 1;

        if self.cache.len() >= self.capacity {
            self.cache.pop_front();
        }
        self.cache.push_back((block, buffer));
        Ok(())
    }
}

/// `pread` 循环：`FileExt::read_at` 可能短读，`read_exact_at` 不保证。
fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        match file.read_at(buffer, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "文件比 stat 报的短（正在被别的程序改？）",
                ))
            }
            Ok(read) => {
                buffer = &mut buffer[read..];
                offset += read as u64;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// 解析用户输入的偏移：接受 `0x1f40`、`0X1F40`、`8000`（十进制）。
///
/// 不放宽到"裸十六进制"：`1000` 到底是十进制还是十六进制必须说清楚，
/// 猜错会跳到完全不同的位置。
pub fn parse_offset(input: &str) -> Option<u64> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let (digits, radix) = match input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
    {
        Some(rest) => (rest, 16),
        None => (input, 10),
    };
    if digits.is_empty() {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

/// 在文件里找一段字节（hex 页的查找）。
///
/// 只返回**起始偏移**，最多 `max_hits` 个——hex 视图里关键是"跳到哪一行"，
/// 命中数上千时既没人看、也没必要把整份文件的匹配都攒在内存里。
///
/// 分块读 + 携带上一块末尾 `needle.len() - 1` 字节，所以跨块边界的匹配也能找到；
/// 跨块的重复命中靠"偏移必须严格递增"去掉。
pub fn find_all(path: impl AsRef<Path>, needle: &[u8], max_hits: usize) -> io::Result<Vec<u64>> {
    find_all_with_block(path.as_ref(), needle, max_hits, DEFAULT_BLOCK_BYTES)
}

fn find_all_with_block(
    path: &Path,
    needle: &[u8],
    max_hits: usize,
    block_bytes: usize,
) -> io::Result<Vec<u64>> {
    if needle.is_empty() || max_hits == 0 {
        return Ok(Vec::new());
    }
    let block_bytes = block_bytes.max(needle.len() * 2).max(BYTES_PER_ROW);
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; block_bytes];
    let mut carry: Vec<u8> = Vec::new();
    let mut base: u64 = 0; // buffer[0] 的绝对偏移
    let mut hits: Vec<u64> = Vec::new();

    loop {
        let read = read_some(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        let data = &buffer[..read];

        // 拼上上一块的尾巴，保证跨块匹配不被漏掉
        let mut hay = Vec::with_capacity(carry.len() + data.len());
        hay.extend_from_slice(&carry);
        hay.extend_from_slice(data);
        let hay_base = base.saturating_sub(carry.len() as u64);

        let mut from = 0;
        while let Some(found) = find(&hay[from..], needle) {
            let offset = hay_base + (from + found) as u64;
            if hits.last().map(|last| offset > *last).unwrap_or(true) {
                hits.push(offset);
                if hits.len() >= max_hits {
                    return Ok(hits);
                }
            }
            from += found + 1;
        }

        base += read as u64;
        let keep = needle.len().saturating_sub(1).min(hay.len());
        carry.clear();
        carry.extend_from_slice(&hay[hay.len() - keep..]);
    }
    Ok(hits)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 读一些字节（可能短读，返回 0 表示 EOF）。
fn read_some(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    use std::io::Read;
    loop {
        match file.read(buffer) {
            Ok(read) => return Ok(read),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn total_rows_rounds_up() {
        assert_eq!(total_rows(0), 0);
        assert_eq!(total_rows(1), 1);
        assert_eq!(total_rows(15), 1);
        assert_eq!(total_rows(16), 1);
        assert_eq!(total_rows(17), 2);
    }

    #[test]
    fn row_and_offset_map_back_and_forth() {
        for row in 0..1000u64 {
            assert_eq!(row_of_offset(row_offset(row)), row);
        }
        // 偏移落在行内任意位置都要归到这一行
        assert_eq!(row_of_offset(0), 0);
        assert_eq!(row_of_offset(15), 0);
        assert_eq!(row_of_offset(16), 1);
        assert_eq!(row_of_offset(31), 1);
    }

    #[test]
    fn offset_width_switches_at_4gib() {
        assert_eq!(offset_width(0), 8);
        assert_eq!(offset_width(u32::MAX as u64), 8);
        assert_eq!(offset_width(u32::MAX as u64 + 1), 16);
    }

    #[test]
    fn formats_a_full_row() {
        let bytes = b"Hello World\n~\xe4\xbd\xa0";
        assert_eq!(bytes.len(), 16);
        let line = row_text(8, 0x0000_0120, bytes);
        assert_eq!(
            line,
            "00000120  48 65 6c 6c 6f 20 57 6f  72 6c 64 0a 7e e4 bd a0  |Hello World.~...|"
        );
    }

    #[test]
    fn pads_a_short_last_row_so_the_ascii_column_stays_aligned() {
        let full = row_text(8, 0, &[b'x'; 16]);
        let short = row_text(8, 0, b"abc");
        assert_eq!(short.len(), full.len(), "短行必须补齐，否则 ASCII 列歪掉");
        assert!(short.ends_with("|abc             |"), "{short}");
        // 短行的无法打印部分不能把 '|' 挤走
        assert_eq!(short.find('|'), full.find('|'), "'|' 必须在同一列");
    }

    #[test]
    fn width_is_16_for_huge_files() {
        let line = row_text(16, 0x1_0000_0000, &[0x41]);
        assert!(line.starts_with("0000000100000000  "), "{line}");
    }

    fn temp_path(name: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "mojia-text-core-{}-{}-{name}",
            std::process::id(),
            unique
        ))
    }

    fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path = temp_path(name);
        fs::write(&path, bytes).expect("写临时文件");
        path
    }

    /// 100 字节，内容就是 0,1,2,…（便于断言读了哪块）
    fn sample_bytes(len: usize) -> Vec<u8> {
        (0..len).map(|value| value as u8).collect()
    }

    #[test]
    fn reads_rows_and_reuses_the_block_cache() {
        let path = write_temp("cache", &sample_bytes(100));
        let file = File::open(&path).unwrap();
        let mut chunks = Chunks::with_block(file, 100, 32, 2);

        assert_eq!(chunks.rows(), 7, "100 字节 = 6 满行 + 1 行 4 字节");
        assert_eq!(chunks.row(0).unwrap(), &sample_bytes(16)[..]);
        assert_eq!(chunks.disk_reads(), 1, "第 0 行读了第 0 块");
        assert_eq!(chunks.row(1).unwrap(), &sample_bytes(32)[16..32]);
        assert_eq!(chunks.disk_reads(), 1, "第 1 行还在第 0 块里");

        // 第 2 行（偏移 32）落在第 1 块：块大小 32 → 每块 2 行
        assert_eq!(chunks.row(2).unwrap(), &sample_bytes(64)[32..48]);
        assert_eq!(chunks.disk_reads(), 2);

        // 最后一行短读
        assert_eq!(
            chunks.row(6).unwrap(),
            &[96u8, 97, 98, 99],
            "末行只剩 4 个字节"
        );
        fs::remove_file(&path).ok();
    }

    #[test]
    fn last_row_is_short_and_out_of_range_is_empty() {
        let path = write_temp("short", &sample_bytes(20));
        let file = File::open(&path).unwrap();
        let mut chunks = Chunks::with_block(file, 20, 32, 2);

        assert_eq!(chunks.row(0).unwrap().len(), 16);
        assert_eq!(chunks.row(1).unwrap().len(), 4, "第 20 字节之后没有了");
        assert!(chunks.row(2).unwrap().is_empty(), "越界给空切片，不报错");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn evicts_old_blocks_when_the_cache_is_full() {
        let path = write_temp("evict", &sample_bytes(96));
        let file = File::open(&path).unwrap();
        let mut chunks = Chunks::with_block(file, 96, 16, 1);

        chunks.row(0).unwrap(); // 块 0
        chunks.row(1).unwrap(); // 块 1（挤掉块 0）
        chunks.row(0).unwrap(); // 块 0 再来一次：必须重新读盘
        assert_eq!(chunks.disk_reads(), 3);
        fs::remove_file(&path).ok();
    }

    #[test]
    fn block_size_is_rounded_up_to_whole_rows() {
        let path = write_temp("round", &sample_bytes(64));
        let file = File::open(&path).unwrap();
        let chunks = Chunks::with_block(file, 64, 17, 2);
        assert_eq!(
            chunks.block_bytes, 32,
            "17 字节的块会切裂一行，向上取整到 32"
        );
        fs::remove_file(&path).ok();
    }

    #[test]
    fn empty_file_has_no_rows() {
        let path = write_temp("empty", b"");
        let file = File::open(&path).unwrap();
        let mut chunks = Chunks::with_block(file, 0, 32, 2);
        assert_eq!(chunks.rows(), 0);
        assert!(chunks.is_empty());
        assert!(chunks.row(0).unwrap().is_empty());
        fs::remove_file(&path).ok();
    }

    #[test]
    fn parses_offsets_with_an_explicit_base() {
        assert_eq!(parse_offset("0x1f40"), Some(0x1f40));
        assert_eq!(parse_offset("0X1F40"), Some(0x1f40));
        assert_eq!(parse_offset("8000"), Some(8000), "裸数字是十进制");
        assert_eq!(parse_offset("  0x10  "), Some(16));
        assert_eq!(parse_offset("0x"), None);
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("abc"), None, "不带 0x 的字母不当十六进制");
        assert_eq!(parse_offset("0xzz"), None);
    }

    #[test]
    fn finds_bytes_inside_a_file() {
        let path = write_temp("find", b"..needle....needle..");
        let mut hits = find_all(&path, b"needle", 10).unwrap();
        hits.sort();
        assert_eq!(hits, vec![2, 12]);
        fs::remove_file(&path).ok();
    }

    #[test]
    fn finds_bytes_across_block_boundaries() {
        // 块大小 8，needle 4 字节，故意让匹配跨在 8 的边界上
        let content = b"aaaaNEEDLEbbbbNEEDLEcc";
        let path = write_temp("find-across", content);
        let mut hits = find_all_with_block(&path, b"NEEDLE", 10, 8).unwrap();
        hits.sort();
        let expected: Vec<u64> = content
            .windows(6)
            .enumerate()
            .filter(|(_, w)| *w == b"NEEDLE")
            .map(|(index, _)| index as u64)
            .collect();
        assert_eq!(hits, expected, "跨块匹配不能漏");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn honours_the_hit_limit() {
        let path = write_temp("find-limit", &vec![b'x'; 1000]);
        let hits = find_all(&path, b"xx", 3).unwrap();
        assert_eq!(hits.len(), 3, "上限就是上限");
        assert_eq!(hits, vec![0, 1, 2], "重叠匹配也要按顺序给出");
        fs::remove_file(&path).ok();
    }

    #[test]
    fn empty_needle_and_no_match() {
        let path = write_temp("find-none", b"abcdef");
        assert!(
            find_all(&path, b"", 10).unwrap().is_empty(),
            "空 needle 不搜"
        );
        assert!(
            find_all(&path, b"zzz", 10).unwrap().is_empty(),
            "找不到就是空"
        );
        assert!(
            find_all_with_block(&path, b"abc", 10, 1)
                .unwrap()
                .contains(&0),
            "块小于 needle 也要能搜"
        );
        fs::remove_file(&path).ok();
    }

    #[test]
    fn formats_rows_through_the_cache() {
        let content = b"Hello World\nbinary";
        let path = write_temp("format", content);
        let file = File::open(&path).unwrap();
        let mut chunks = Chunks::with_block(file, content.len() as u64, 32, 2);
        assert_eq!(
            chunks.row_text(0).unwrap(),
            "00000000  48 65 6c 6c 6f 20 57 6f  72 6c 64 0a 62 69 6e 61  |Hello World.bina|"
        );

        // 末行只有 2 个字节：ASCII 列必须还在同一竖线上
        let last = chunks.row_text(1).unwrap();
        assert!(last.starts_with("00000010  72 79 "), "{last}");
        assert!(last.ends_with("|ry              |"), "{last}");
        assert_eq!(
            last.len(),
            chunks.row_text(0).unwrap().len(),
            "短行补齐后与满行等长"
        );
        fs::remove_file(&path).ok();
    }
}
