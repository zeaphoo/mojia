//! 文本 / 二进制嗅探（`docs/26` §6.4）。
//!
//! 只嗅前 8 KiB：判定结果只在「文件打不开」或「要决定进哪个视图」时被用户看见。
//!
//! 三档结论（`docs/26` §6.4）：
//!
//! - [`Sniff::Text`]：合法 UTF-8（含 UTF-8 BOM）；
//! - [`Sniff::TextNonUtf8`]：没 NUL、不是 UTF-16/32，但不是合法 UTF-8 →
//!   **仍然按文本打开**，让 `GtkSourceFileLoader` 用候选编码解（GB18030/Big5 老文件
//!   就是这一档）。一上来就丢进 hex 对中文用户是错的；
//! - [`Sniff::Binary`]：有 NUL 或有 UTF-16/32 BOM —— 真的不是文本流。

/// 嗅探读多少字节。
pub const SNIFF_LEN: usize = 8 * 1024;

/// 非法 UTF-8 字节占比超过这个值就认为是**非 UTF-8 文本**（不是二进制）。
///
/// 30% 是拍的但有意停留在这个量级：单个高位字节（比如 GB18030 的中文）会让
/// 整段都不合法，而真正的“文本”里非法序列总是零星的。
pub const MAX_INVALID_UTF8_RATIO: f64 = 0.30;

/// 嗅探结论。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sniff {
    Text,
    /// 没有 NUL、也不是 UTF-16/32，但**不是合法 UTF-8**。
    ///
    /// 这是中文桌面上的日常情况：GB18030 / Big5 / Shift_JIS 的老文件。
    /// 它们既不该进 hex（用户要看的是字，不是偏移表），也不该被当成"坏文件"——
    /// 正确的做法是**按文本打开**，让 `GtkSourceFileLoader` 用候选编码去解，
    /// 解出来的编码显示在状态栏里，还能「用编码重新打开」。
    ///
    /// 判成二进制只留给 NUL / UTF-16 BOM 这种"真的不是文本流"的情况。
    TextNonUtf8,
    /// 二进制，并且**记得原因**——hex 页的横幅要把它说出来，否则用户只知道
    /// “打不开”，不知道我们凭什么这么判断。
    Binary(BinaryReason),
}

impl Sniff {
    pub const fn is_binary(self) -> bool {
        matches!(self, Sniff::Binary(_))
    }

    /// 需要给用户提示"可能不是 UTF-8"。
    pub const fn is_non_utf8_text(self) -> bool {
        matches!(self, Sniff::TextNonUtf8)
    }
}

/// 判成二进制的理由。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinaryReason {
    /// 有 BOM，但是 UTF-16/32。v1 不做转码（转码保存是数据风险，见 `docs/26` R2）。
    Utf16Bom,
    Utf32Bom,
    /// 头里有 NUL 字节。这是最可靠的信号（除了上面的 UTF-16/32）。
    NulBytes,
    /// 非法 UTF-8 占比过高。
    InvalidUtf8,
}

impl BinaryReason {
    /// 给用户看的一句话（中文，直接进横幅）。
    pub const fn label(self) -> &'static str {
        match self {
            BinaryReason::Utf16Bom => "UTF-16 文本，v1 不做转码，先按十六进制看",
            BinaryReason::Utf32Bom => "UTF-32 文本，v1 不做转码，先按十六进制看",
            BinaryReason::NulBytes => "含 NUL 字节",
            BinaryReason::InvalidUtf8 => "不是合法的 UTF-8",
        }
    }
}

/// 嗅探一段**文件头部**的字节。
///
/// 调用方负责只读文件头（见 [`SNIFF_LEN`]）；传整文件也行，但没必要。
pub fn sniff(head: &[u8]) -> Sniff {
    if head.is_empty() {
        return Sniff::Text;
    }
    // BOM 必须先判：UTF-16/32 里天然全是 NUL 字节，先看 NUL 只会误报成 NulBytes。
    if let Some(reason) = bom_reason(head) {
        return Sniff::Binary(reason);
    }
    if head.contains(&0) {
        return Sniff::Binary(BinaryReason::NulBytes);
    }

    let body = strip_utf8_bom(head);
    if body.is_empty() {
        return Sniff::Text;
    }
    let invalid = invalid_utf8_bytes(body);
    if invalid as f64 / body.len() as f64 > MAX_INVALID_UTF8_RATIO {
        // 看起来不像 UTF-8，但也不像二进制：交给 loader 用候选编码去猜
        Sniff::TextNonUtf8
    } else {
        Sniff::Text
    }
}

/// UTF-16/32 的 BOM → 判二进制的理由。UTF-8 的 BOM 不算（它只是签名，见 [`strip_utf8_bom`]）。
fn bom_reason(head: &[u8]) -> Option<BinaryReason> {
    match head {
        // UTF-32 LE 必须排在 UTF-16 LE 之前：`FF FE 00 00` 的前两字节正是 UTF-16 LE 的 BOM
        [0xFF, 0xFE, 0x00, 0x00, ..] => Some(BinaryReason::Utf32Bom),
        [0x00, 0x00, 0xFE, 0xFF, ..] => Some(BinaryReason::Utf32Bom),
        [0xFE, 0xFF, ..] => Some(BinaryReason::Utf16Bom),
        [0xFF, 0xFE, ..] => Some(BinaryReason::Utf16Bom),
        _ => None,
    }
}

fn strip_utf8_bom(head: &[u8]) -> &[u8] {
    head.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(head)
}

/// 数一数有多少字节**不可能属于**合法 UTF-8。
///
/// 结尾被 8 KiB 切断的半个多字节序列**不算**非法——那是我们读得少，不是文件坏。
fn invalid_utf8_bytes(bytes: &[u8]) -> usize {
    let mut rest = bytes;
    let mut invalid = 0;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(_) => break,
            Err(err) => {
                let valid = err.valid_up_to();
                match err.error_len() {
                    // 有一段确定的坏字节：跳过它继续
                    Some(bad) => {
                        invalid += bad;
                        rest = &rest[valid + bad..];
                    }
                    // 结尾不完整：当成有效的前缀
                    None => break,
                }
            }
        }
    }
    invalid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(reason: BinaryReason) -> Sniff {
        Sniff::Binary(reason)
    }

    #[test]
    fn empty_is_text() {
        assert_eq!(sniff(b""), Sniff::Text, "空文件是文本");
    }

    #[test]
    fn plain_ascii_and_utf8_are_text() {
        assert_eq!(sniff(b"hello world\n"), Sniff::Text);
        assert_eq!(sniff("你好，世界\n".as_bytes()), Sniff::Text);
        assert_eq!(sniff("emoji 🎉 与表格 ✓\n".as_bytes()), Sniff::Text);
    }

    #[test]
    fn utf8_bom_is_still_text() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("带 BOM 的文本\n".as_bytes());
        assert_eq!(sniff(&bytes), Sniff::Text);
    }

    #[test]
    fn utf16_and_utf32_boms_are_flagged_with_reason() {
        // UTF-16 LE/BE
        assert_eq!(
            sniff(&[0xFF, 0xFE, b'a', 0x00]),
            binary(BinaryReason::Utf16Bom)
        );
        assert_eq!(
            sniff(&[0xFE, 0xFF, 0x00, b'a']),
            binary(BinaryReason::Utf16Bom)
        );
        // UTF-32 LE 的前两字节长得和 UTF-16 LE 一样，顺序判断错了就会给错理由
        assert_eq!(
            sniff(&[0xFF, 0xFE, 0x00, 0x00, b'a', 0, 0, 0]),
            binary(BinaryReason::Utf32Bom)
        );
        assert_eq!(
            sniff(&[0x00, 0x00, 0xFE, 0xFF, 0, 0, 0, b'a']),
            binary(BinaryReason::Utf32Bom)
        );
    }

    #[test]
    fn nul_bytes_mean_binary() {
        assert_eq!(
            sniff(b"abc\0def"),
            binary(BinaryReason::NulBytes),
            "文本里不会出现 NUL"
        );
        // 没有 BOM 的 UTF-16（中文 Windows 上很常见）
        assert_eq!(
            sniff(&[b'a', 0x00, b'b', 0x00]),
            binary(BinaryReason::NulBytes)
        );
    }

    #[test]
    fn truncated_multibyte_tail_is_not_invalid() {
        // "你" 是 E4 BD A0，只留下前两字节 —— 这是我们读得少，不是文件坏
        let mut bytes = b"hello ".to_vec();
        bytes.extend_from_slice(&[0xE4, 0xBD]);
        assert_eq!(sniff(&bytes), Sniff::Text);
    }

    #[test]
    fn mostly_invalid_utf8_is_still_text() {
        // 一半坏字节，远超 30% —— 但不是二进制：GB18030/Big5 的老文件就长这样
        let mut bytes = Vec::new();
        for i in 0..64 {
            bytes.push(if i % 2 == 0 { 0x80 } else { b'a' });
        }
        assert_eq!(sniff(&bytes), Sniff::TextNonUtf8);

        // 零星坏字节（10%）仍算文本
        let mut bytes = vec![b'a'; 90];
        bytes.extend_from_slice(&[0x80; 10]);
        assert_eq!(sniff(&bytes), Sniff::Text, "零星坏字节不该判成二进制");
    }

    #[test]
    fn ratio_boundary_is_strictly_greater() {
        // 正好 30% 坏字节：不算“超过”，留在文本侧
        let mut bytes = vec![b'a'; 70];
        bytes.extend_from_slice(&[0x80; 30]);
        assert_eq!(sniff(&bytes), Sniff::Text);
        // 31% 就翻到「非 UTF-8 文本」（仍然按文本打开，只是要提示编码）
        let mut bytes = vec![b'a'; 69];
        bytes.extend_from_slice(&[0x80; 31]);
        assert_eq!(sniff(&bytes), Sniff::TextNonUtf8);
    }

    #[test]
    fn gb18030_chinese_is_text_not_binary() {
        // "中文测试" 的 GB18030 编码：D6 D0 CE C4 B2 E2 CA D4
        let bytes = [0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4, b'\n'];
        assert_eq!(
            sniff(&bytes),
            Sniff::TextNonUtf8,
            "GB18030 文本绝不能进 hex（中文用户的老文件全是这个）"
        );
        assert!(!sniff(&bytes).is_binary());
    }

    #[test]
    fn only_utf8_bom_is_text() {
        assert_eq!(
            sniff(&[0xEF, 0xBB, 0xBF]),
            Sniff::Text,
            "只有 BOM 没有内容的文件也是文本"
        );
    }
}
