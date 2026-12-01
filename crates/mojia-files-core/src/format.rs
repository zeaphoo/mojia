//! 尺寸、时间、计数的显示文案。
//!
//! 尺寸走 `g_format_size`（SI，1000 进制），与 Nautilus 的一致；
//! 时间按 Nautilus 的"简单"格式：今天 → `HH:MM`，昨天 → `昨天 HH:MM`，
//! 今年 → `M月D日`，更早 → `YYYY年M月D日`。

/// 空值占位符（目录大小、缺失的修改时间）。
pub const MISSING: &str = "—";

/// 文件大小的显示文字；`None`（目录）显示 `—`。
pub fn size_text(size: Option<u64>) -> String {
    match size {
        Some(bytes) => glib::format_size(bytes).to_string(),
        None => MISSING.to_string(),
    }
}

/// 修改时间的显示文字。
pub fn modified_text(modified: Option<i64>, now: i64) -> String {
    let Some(seconds) = modified else {
        return MISSING.to_string();
    };
    let Ok(when) = glib::DateTime::from_unix_local(seconds) else {
        return MISSING.to_string();
    };
    let Ok(today) = glib::DateTime::from_unix_local(now) else {
        return MISSING.to_string();
    };
    let clock = |value: &glib::DateTime| {
        value
            .format("%H:%M")
            .map(|text| text.to_string())
            .unwrap_or_else(|_| String::new())
    };
    if same_day(&when, &today) {
        return clock(&when);
    }
    let yesterday = glib::DateTime::from_unix_local(now - 86_400);
    if yesterday.as_ref().is_ok_and(|day| same_day(&when, day)) {
        return format!("昨天 {}", clock(&when));
    }
    if when.year() == today.year() {
        return format!("{}月{}日", when.month(), when.day_of_month());
    }
    format!(
        "{}年{}月{}日",
        when.year(),
        when.month(),
        when.day_of_month()
    )
}

/// 项目计数：`共 N 项` / `已选 M 项，共 N 项`。
pub fn items_text(total: u32, selected: u32) -> String {
    if selected == 0 {
        format!("共 {total} 项")
    } else {
        format!("已选 {selected} 项，共 {total} 项")
    }
}

fn same_day(a: &glib::DateTime, b: &glib::DateTime) -> bool {
    a.year() == b.year() && a.month() == b.month() && a.day_of_month() == b.day_of_month()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epoch(year: i32, month: i32, day: i32, hour: i32) -> i64 {
        glib::DateTime::new(&glib::TimeZone::local(), year, month, day, hour, 0, 0.0)
            .expect("合法日期")
            .to_unix()
    }

    #[test]
    fn size_text_is_missing_for_directories() {
        assert_eq!(size_text(None), MISSING);
        assert!(!size_text(Some(1024)).is_empty());
    }

    #[test]
    fn missing_time_shows_dash() {
        assert_eq!(modified_text(None, epoch(2026, 6, 15, 12)), MISSING);
    }

    #[test]
    fn today_shows_clock_only() {
        let now = epoch(2026, 6, 15, 18);
        let some_hour = epoch(2026, 6, 15, 9);
        let text = modified_text(Some(some_hour), now);
        assert!(text.contains(':'), "今天是时钟格式，实际 {text}");
        assert!(!text.contains('月'), "今天不该出现日期，实际 {text}");
    }

    #[test]
    fn yesterday_is_labelled() {
        let now = epoch(2026, 6, 15, 18);
        let text = modified_text(Some(epoch(2026, 6, 14, 9)), now);
        assert!(text.starts_with("昨天 "), "实际 {text}");
    }

    #[test]
    fn this_year_shows_month_and_day() {
        let now = epoch(2026, 6, 15, 18);
        let text = modified_text(Some(epoch(2026, 3, 2, 9)), now);
        assert_eq!(text, "3月2日");
    }

    #[test]
    fn older_shows_the_year() {
        let now = epoch(2026, 6, 15, 18);
        let text = modified_text(Some(epoch(2024, 3, 2, 9)), now);
        assert_eq!(text, "2024年3月2日");
    }

    #[test]
    fn items_text_counts_selection() {
        assert_eq!(items_text(12, 0), "共 12 项");
        assert_eq!(items_text(12, 2), "已选 2 项，共 12 项");
    }
}
