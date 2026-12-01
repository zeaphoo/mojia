//! 可选属性的读取。
//!
//! 为什么要这么小心：GLib ≥ 2.76 的强类型 getter（`get_size` 之类）对**缺失**的属性会
//! 打 critical 警告，而 gvfs 的网络后端确实会漏报属性（SMB 浏览、MTP 手机）。
//! 所以一律先 `has_attribute` 再读，"没报"与"报了假"要能区分开。

/// 字符串属性；缺失或空串都当"没有"。
pub fn string(info: &gio::FileInfo, attribute: &str) -> Option<String> {
    if !info.has_attribute(attribute) {
        return None;
    }
    info.attribute_string(attribute)
        .map(|value| value.trim_end_matches('\0').to_string())
        .filter(|value| !value.is_empty())
}

/// 布尔属性；只有后端真的报了才返回 `Some`。
pub fn boolean(info: &gio::FileInfo, attribute: &str) -> Option<bool> {
    info.has_attribute(attribute)
        .then(|| info.boolean(attribute))
}

/// 无符号整数属性。
pub fn uint64(info: &gio::FileInfo, attribute: &str) -> Option<u64> {
    info.has_attribute(attribute)
        .then(|| info.attribute_uint64(attribute))
}

/// 时间属性（Unix 秒）。
///
/// GIO 把 `stat` 的有符号秒数塞进无符号属性，所以 1970 年之前的时间读回来是同一批
/// 比特；这里按有符号解释，负值才是"真·1970 之前"，而不是 2106 年。
pub fn time(info: &gio::FileInfo, attribute: &str) -> Option<i64> {
    if !info.has_attribute(attribute) {
        return None;
    }
    #[allow(clippy::cast_possible_wrap)]
    Some(info.attribute_uint64(attribute) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info_with(pairs: &[(&str, &str)]) -> gio::FileInfo {
        let info = gio::FileInfo::new();
        for (key, value) in pairs {
            info.set_attribute_string(key, value);
        }
        info
    }

    #[test]
    fn empty_string_counts_as_missing() {
        let info = info_with(&[("standard::content-type", "")]);
        assert_eq!(string(&info, "standard::content-type"), None);
    }

    #[test]
    fn missing_attribute_is_none_not_false() {
        let info = info_with(&[]);
        assert_eq!(boolean(&info, "access::can-trash"), None);
        assert_eq!(bool_unwrap(&info), None);
    }

    fn bool_unwrap(info: &gio::FileInfo) -> Option<bool> {
        boolean(info, "access::can-delete")
    }

    #[test]
    fn times_read_back_signed() {
        let info = gio::FileInfo::new();
        // 1969-12-31T23:59:59Z：无符号读法是天文数字，有符号读法是 -1
        info.set_attribute_uint64("time::modified", u64::MAX);
        assert_eq!(time(&info, "time::modified"), Some(-1));
    }
}
