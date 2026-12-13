//! 候选编码清单（「重新用编码打开」菜单的数据源）。
//!
//! 真正的**探测**不在这里——`GtkSourceFileLoader` 会做（`docs/26` §5.1）。
//! 这里只提供用户手动挑选的清单：本项目的用户群是中文用户，所以 CJK 编码排在前面。
//!
//! `id` 是 iconv 的名字，UI 层用它构造 `GtkSourceEncoding::for_name`。

/// 一个候选编码。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Candidate {
    /// iconv / `GtkSourceEncoding` 认的名字。
    pub id: &'static str,
    /// 菜单里显示的文字。
    pub label: &'static str,
}

/// 候选清单（顺序 = 菜单顺序）。
pub const CANDIDATES: &[Candidate] = &[
    Candidate {
        id: "UTF-8",
        label: "UTF-8（推荐）",
    },
    Candidate {
        id: "GB18030",
        label: "GB18030（简体中文）",
    },
    Candidate {
        id: "GBK",
        label: "GBK（简体中文，旧文件）",
    },
    Candidate {
        id: "BIG5",
        label: "Big5（繁體中文）",
    },
    Candidate {
        id: "SHIFT_JIS",
        label: "Shift_JIS（日本語）",
    },
    Candidate {
        id: "EUC-KR",
        label: "EUC-KR（한국어）",
    },
    Candidate {
        id: "WINDOWS-1252",
        label: "Windows-1252（西欧）",
    },
    Candidate {
        id: "ISO-8859-15",
        label: "ISO-8859-15（西欧，含 €）",
    },
];

/// 默认编码。
pub const DEFAULT_ID: &str = "UTF-8";

/// 按 id 找候选（大小写不敏感：`gtk_source_encoding_for_name` 也是这个脾气）。
pub fn by_id(id: &str) -> Option<&'static Candidate> {
    CANDIDATES
        .iter()
        .find(|candidate| candidate.id.eq_ignore_ascii_case(id))
}

/// 菜单标题：当前编码不在清单里时也要能显示。
pub fn label_for(id: &str) -> String {
    match by_id(id) {
        Some(candidate) => candidate.label.to_string(),
        None => format!("{id}（其它）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_first_and_utf8() {
        assert_eq!(CANDIDATES[0].id, DEFAULT_ID);
        assert_eq!(by_id(DEFAULT_ID).map(|c| c.id), Some("UTF-8"));
    }

    #[test]
    fn lookup_is_case_insensitive() {
        assert_eq!(by_id("utf-8").map(|c| c.id), Some("UTF-8"));
        assert_eq!(by_id("gb18030").map(|c| c.id), Some("GB18030"));
        assert!(by_id("no-such-encoding").is_none());
    }

    #[test]
    fn cjk_candidates_come_before_western_ones() {
        let position = |id: &str| CANDIDATES.iter().position(|c| c.id == id).unwrap();
        assert!(position("GB18030") < position("WINDOWS-1252"));
        assert!(position("BIG5") < position("ISO-8859-15"));
    }

    #[test]
    fn label_falls_back_to_the_raw_name() {
        assert_eq!(label_for("GB18030"), "GB18030（简体中文）");
        assert_eq!(label_for("KOI8-R"), "KOI8-R（其它）");
    }

    #[test]
    fn ids_are_unique() {
        for (index, candidate) in CANDIDATES.iter().enumerate() {
            assert!(
                !CANDIDATES[index + 1..]
                    .iter()
                    .any(|other| other.id.eq_ignore_ascii_case(candidate.id)),
                "重复的编码 id: {}",
                candidate.id
            );
        }
    }
}
