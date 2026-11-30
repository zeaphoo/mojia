//! Native Chinese lunar calendar conversion (1900-2099).

use chrono::{Datelike, NaiveDate, Weekday};

use super::lunar_data::LUNAR_YEAR_INFOS;

const BASE_YEAR: i32 = 1900;
const BASE_DATE: (i32, u32, u32) = (1900, 1, 31);

const STEMS: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const BRANCHES: [&str; 12] = [
    "子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥",
];
const ZODIACS: [&str; 12] = [
    "鼠", "牛", "虎", "兔", "龙", "蛇", "马", "羊", "猴", "鸡", "狗", "猪",
];
const MONTH_NAMES: [&str; 12] = [
    "正月", "二月", "三月", "四月", "五月", "六月", "七月", "八月", "九月", "十月", "冬月", "腊月",
];
const DAY_NAMES: [&str; 30] = [
    "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十", "十一", "十二",
    "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十", "廿一", "廿二", "廿三", "廿四",
    "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LunarDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub is_leap: bool,
}

fn year_info(year: i32) -> Option<u32> {
    let index = (year - BASE_YEAR) as usize;
    LUNAR_YEAR_INFOS.get(index).copied()
}

fn leap_month(info: u32) -> u32 {
    info & 0x0f
}

fn leap_days(info: u32) -> u32 {
    if info & 0x10000 != 0 {
        30
    } else {
        29
    }
}

fn month_days(info: u32, month: u32) -> u32 {
    if info & (0x10000 >> month) != 0 {
        30
    } else {
        29
    }
}

fn year_days(info: u32) -> u32 {
    let mut days = 29 * 12;
    let mut bits = info >> 4;
    for _ in 0..12 {
        if bits & 1 != 0 {
            days += 1;
        }
        bits >>= 1;
    }
    let leap = leap_month(info);
    if leap > 0 {
        days += leap_days(info);
    }
    days
}

/// Convert a Gregorian date to the Chinese lunar date.
pub fn solar_to_lunar(year: i32, month: u32, day: u32) -> Option<LunarDate> {
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let base = NaiveDate::from_ymd_opt(BASE_DATE.0, BASE_DATE.1, BASE_DATE.2)?;
    let mut offset = (date - base).num_days();
    if offset < 0 {
        return None;
    }

    let mut lunar_year = BASE_YEAR;
    while lunar_year < BASE_YEAR + LUNAR_YEAR_INFOS.len() as i32 {
        let info = year_info(lunar_year)?;
        let days = year_days(info) as i64;
        if offset < days {
            break;
        }
        offset -= days;
        lunar_year += 1;
    }

    let info = year_info(lunar_year)?;
    let leap = leap_month(info);
    let mut lunar_month = 1;
    let mut is_leap = false;
    loop {
        if lunar_month > 12 {
            return None;
        }
        let days = if is_leap {
            leap_days(info)
        } else {
            month_days(info, lunar_month)
        } as i64;
        if offset < days {
            break;
        }
        offset -= days;

        if leap > 0 && lunar_month == leap && !is_leap {
            is_leap = true;
        } else {
            if is_leap {
                is_leap = false;
            }
            lunar_month += 1;
        }
    }

    Some(LunarDate {
        year: lunar_year,
        month: lunar_month,
        day: offset as u32 + 1,
        is_leap,
    })
}

fn ganzhi(year: i32) -> String {
    let index = (year - 4).rem_euclid(60) as usize;
    format!("{}{}", STEMS[index % 10], BRANCHES[index % 12])
}

fn zodiac(year: i32) -> &'static str {
    ZODIACS[(year - 4).rem_euclid(12) as usize]
}

fn month_name(lunar: &LunarDate) -> String {
    let name = MONTH_NAMES[(lunar.month - 1) as usize];
    if lunar.is_leap {
        format!("闰{name}")
    } else {
        name.to_string()
    }
}

fn day_name(day: u32) -> &'static str {
    DAY_NAMES.get((day - 1) as usize).copied().unwrap_or("")
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "星期一",
        Weekday::Tue => "星期二",
        Weekday::Wed => "星期三",
        Weekday::Thu => "星期四",
        Weekday::Fri => "星期五",
        Weekday::Sat => "星期六",
        Weekday::Sun => "星期日",
    }
}

fn apply_template(template: &str, lunar: &LunarDate, weekday: &str) -> String {
    let month = month_name(lunar);
    let day = day_name(lunar.day);
    let short_day = if (21..=29).contains(&lunar.day) {
        day
    } else {
        day
    };
    let mut output = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        output.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            output.push_str(&rest[start..]);
            return output;
        };
        let field = &rest[start + 1..start + end];
        let value = match field {
            "干支年" => ganzhi(lunar.year).into(),
            "生肖" => zodiac(lunar.year).into(),
            "农历月" => month.clone(),
            "俗称农历月" => month.clone(),
            "农历日" => day.into(),
            "简记农历日" => short_day.into(),
            "星期" => weekday.into(),
            "节气" => String::new(),
            _ => String::new(),
        };
        output.push_str(&value);
        rest = &rest[start + end + 1..];
    }
    output.push_str(rest);
    output
}

/// Format a lunar date using rime-ice's template fields.
pub fn format_lunar(lunar: &LunarDate, template: &str, weekday: Weekday) -> (String, String) {
    let weekday_name = weekday_name(weekday);
    let text = apply_template(template, lunar, weekday_name);
    (text, weekday_name.to_string())
}

pub fn today_lunar() -> Option<(LunarDate, Weekday)> {
    let today = chrono::Local::now().date_naive();
    let lunar = solar_to_lunar(today.year(), today.month(), today.day())?;
    Some((lunar, today.weekday()))
}

pub fn lunar_for_date(year: i32, month: u32, day: u32) -> Option<(LunarDate, Weekday)> {
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let lunar = solar_to_lunar(year, month, day)?;
    Some((lunar, date.weekday()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        let lunar = solar_to_lunar(2024, 2, 10).unwrap();
        assert_eq!((lunar.year, lunar.month, lunar.day), (2024, 1, 1));
        let lunar = solar_to_lunar(2026, 3, 8).unwrap();
        assert_eq!(lunar.month, 1);
    }
}
