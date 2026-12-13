//! 「这条路径该怎么打开」的纯决策（`docs/26` §3 / §6.4）。
//!
//! 这里**只做判断，不做 IO**：调用方把文件长度和嗅探结论递进来，拿回一个计划。
//! 这样阈值边界能被单测钉住，不用造 32 MiB 的真文件。

use crate::sniff::{BinaryReason, Sniff};

/// 超过这个大小的文本文件以**只读**方式打开。
///
/// 32 MiB 是 GtkSourceView 还能在打开瞬间不卡的量级；再大就该是另一个工程
/// （流式文本 + 分页），v1 明确不做（`docs/26` R3）。
pub const TEXT_READ_ONLY_LIMIT: u64 = 32 * 1024 * 1024;

/// 打开方式。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenPlan {
    /// 普通文本，可编辑。
    Text,
    /// 文本但太大：显示，但禁止编辑。
    TextReadOnly,
    /// 文本，但不是合法 UTF-8（GB18030 / Big5 / Shift_JIS 的老文件）。
    ///
    /// 可编辑，只是要提示"编码是猜的"——状态栏会显示 loader 实际用了哪个编码，
    /// 菜单里还能「用编码重新打开」。
    TextOtherEncoding,
    /// 二进制：hex 视图（**永远只读**，见 `docs/26` D4）。
    Hex(BinaryReason),
}

impl OpenPlan {
    /// 这个计划是不是只读。
    pub const fn is_read_only(self) -> bool {
        !matches!(self, OpenPlan::Text | OpenPlan::TextOtherEncoding)
    }

    /// 状态栏 / 横幅用的一句话。
    pub fn label(self) -> &'static str {
        match self {
            OpenPlan::Text => "文本",
            OpenPlan::TextOtherEncoding => "文本（非 UTF-8，编码是猜的）",
            OpenPlan::TextReadOnly => "文本（大文件，只读）",
            OpenPlan::Hex(reason) => match reason {
                BinaryReason::Utf16Bom | BinaryReason::Utf32Bom => {
                    "十六进制（只读，UTF-16/32 未转码）"
                }
                BinaryReason::NulBytes => "十六进制（只读，含 NUL 字节）",
                BinaryReason::InvalidUtf8 => "十六进制（只读，非 UTF-8）",
            },
        }
    }
}

/// 决定怎么打开。`len` 是文件长度，`sniff` 是头部嗅探结论。
pub fn plan(len: u64, sniff: Sniff) -> OpenPlan {
    match sniff {
        // 二进制优先于大小判断：再小也不能塞进文本视图
        Sniff::Binary(reason) => OpenPlan::Hex(reason),
        Sniff::Text | Sniff::TextNonUtf8 if len > TEXT_READ_ONLY_LIMIT => OpenPlan::TextReadOnly,
        Sniff::TextNonUtf8 => OpenPlan::TextOtherEncoding,
        Sniff::Text => OpenPlan::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_small_is_editable() {
        assert_eq!(plan(0, Sniff::Text), OpenPlan::Text);
        assert_eq!(
            plan(TEXT_READ_ONLY_LIMIT, Sniff::Text),
            OpenPlan::Text,
            "正好等于阈值仍然是可编辑的（> 才算超）"
        );
    }

    #[test]
    fn text_just_over_the_threshold_is_read_only() {
        assert_eq!(
            plan(TEXT_READ_ONLY_LIMIT + 1, Sniff::Text),
            OpenPlan::TextReadOnly
        );
        assert!(plan(TEXT_READ_ONLY_LIMIT + 1, Sniff::Text).is_read_only());
    }

    #[test]
    fn binary_always_goes_to_hex_even_when_tiny() {
        let tiny = plan(4, Sniff::Binary(BinaryReason::NulBytes));
        assert_eq!(tiny, OpenPlan::Hex(BinaryReason::NulBytes));
        assert!(tiny.is_read_only());
    }

    #[test]
    fn non_utf8_text_is_editable_text_not_hex() {
        let planned = plan(1024, Sniff::TextNonUtf8);
        assert_eq!(planned, OpenPlan::TextOtherEncoding);
        assert!(!planned.is_read_only(), "GB18030 老文件要能编辑");
        assert!(planned.label().contains("非 UTF-8"));
        // 但也受大文件阈值约束
        assert_eq!(
            self::plan(TEXT_READ_ONLY_LIMIT + 1, Sniff::TextNonUtf8),
            OpenPlan::TextReadOnly
        );
    }

    #[test]
    fn binary_beats_the_size_rule() {
        let huge = plan(
            TEXT_READ_ONLY_LIMIT * 4,
            Sniff::Binary(BinaryReason::InvalidUtf8),
        );
        assert_eq!(
            huge,
            OpenPlan::Hex(BinaryReason::InvalidUtf8),
            "二进制不会因为大就变成「只读文本」"
        );
    }

    #[test]
    fn labels_explain_themselves() {
        assert_eq!(OpenPlan::Text.label(), "文本");
        for reason in [
            BinaryReason::Utf16Bom,
            BinaryReason::Utf32Bom,
            BinaryReason::NulBytes,
            BinaryReason::InvalidUtf8,
        ] {
            let label = OpenPlan::Hex(reason).label();
            assert!(label.contains("只读"), "{label}");
            assert!(label.contains("十六进制"), "{label}");
        }
    }
}
