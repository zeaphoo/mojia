//! Native date/time translator (rime-ice `date_translator.lua`).

use std::sync::Arc;

use chrono::{Datelike, Local, Timelike, Weekday};

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

use super::lunar;

#[derive(Debug, Clone)]
pub struct DateTriggers {
    pub date: String,
    pub time: String,
    pub week: String,
    pub datetime: String,
    pub timestamp: String,
    pub date_zh: String,
    pub date_en: String,
}

impl Default for DateTriggers {
    fn default() -> Self {
        Self {
            date: "rq".into(),
            time: "sj".into(),
            week: "xq".into(),
            datetime: "dt".into(),
            timestamp: "ts".into(),
            date_zh: "rqzh".into(),
            date_en: "rqen".into(),
        }
    }
}

#[derive(Debug)]
pub struct DateTranslator {
    ticket: Ticket,
    triggers: DateTriggers,
}

impl DateTranslator {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            triggers: DateTriggers::default(),
        }
    }

    pub fn with_triggers(ticket: Ticket, triggers: DateTriggers) -> Self {
        Self { ticket, triggers }
    }
}

fn push(fifo: &mut FifoTranslation, segment: &Segment, text: String, input: &str) {
    let mut candidate = Candidate::new_simple("date", segment.start, segment.end, &text, "", input);
    candidate.quality = 100_000.0;
    fifo.append(Arc::new(candidate));
}

fn cn_digits(mut value: i32) -> String {
    let digits = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    if value == 0 {
        return digits[0].to_string();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(digits[(value % 10) as usize]);
        value /= 10;
    }
    out.reverse();
    out.concat()
}

fn cn_number(value: u32) -> String {
    let digits = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match value {
        0 => "〇".into(),
        1..=9 => digits[value as usize].into(),
        10 => "十".into(),
        11..=19 => format!("十{}", digits[(value % 10) as usize]),
        20 => "二十".into(),
        21..=29 => format!("廿{}", digits[(value % 10) as usize]),
        30 => "三十".into(),
        31..=39 => format!("三十{}", digits[(value % 10) as usize]),
        _ => value.to_string(),
    }
}

fn weekday_cn(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "一",
        Weekday::Tue => "二",
        Weekday::Wed => "三",
        Weekday::Thu => "四",
        Weekday::Fri => "五",
        Weekday::Sat => "六",
        Weekday::Sun => "日",
    }
}

fn month_en(month: u32) -> &'static str {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    MONTHS[(month - 1) as usize]
}

fn ordinal(day: u32) -> String {
    let suffix = match day % 100 {
        11..=13 => "th",
        _ => match day % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        },
    };
    format!("{day}{suffix}")
}

impl Translator for DateTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let now = Local::now();
        let date = now.date_naive();
        let mut fifo = FifoTranslation::new();

        if input == self.triggers.date {
            let y = date.year();
            let m = date.month();
            let d = date.day();
            push(&mut fifo, segment, format!("{y:04}-{m:02}-{d:02}"), input);
            push(&mut fifo, segment, format!("{y:04}/{m:02}/{d:02}"), input);
            push(&mut fifo, segment, format!("{y:04}.{m:02}.{d:02}"), input);
            push(&mut fifo, segment, format!("{y:04}{m:02}{d:02}"), input);
            push(&mut fifo, segment, format!("{y}年{m}月{d}日"), input);
        } else if input == self.triggers.time {
            let h = now.hour();
            let period = if (5..11).contains(&h) {
                "早上"
            } else if (11..13).contains(&h) {
                "中午"
            } else if (13..18).contains(&h) {
                "下午"
            } else if (18..24).contains(&h) {
                "晚上"
            } else {
                "凌晨"
            };
            push(&mut fifo, segment, now.format("%H:%M").to_string(), input);
            push(
                &mut fifo,
                segment,
                now.format("%H:%M:%S").to_string(),
                input,
            );
            push(
                &mut fifo,
                segment,
                format!("{period} {}", now.format("%I:%M")),
                input,
            );
            push(
                &mut fifo,
                segment,
                now.format("%I:%M %p").to_string(),
                input,
            );
        } else if input == self.triggers.week {
            let w = weekday_cn(date.weekday());
            push(&mut fifo, segment, format!("星期{w}"), input);
            push(&mut fifo, segment, format!("礼拜{w}"), input);
            push(&mut fifo, segment, format!("周{w}"), input);
        } else if input == self.triggers.datetime {
            push(
                &mut fifo,
                segment,
                now.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
                input,
            );
            push(
                &mut fifo,
                segment,
                now.format("%Y-%m-%d %H:%M:%S").to_string(),
                input,
            );
            push(
                &mut fifo,
                segment,
                now.format("%Y%m%d%H%M%S").to_string(),
                input,
            );
        } else if input == self.triggers.timestamp {
            push(&mut fifo, segment, now.timestamp().to_string(), input);
        } else if input == self.triggers.date_zh {
            let lunar = lunar::solar_to_lunar(date.year(), date.month(), date.day());
            if let Some(lunar) = lunar {
                let year = cn_digits(lunar.year);
                push(
                    &mut fifo,
                    segment,
                    format!(
                        "{year}年{}月{}日",
                        cn_number(lunar.month),
                        cn_number(lunar.day)
                    ),
                    input,
                );
            }
            push(
                &mut fifo,
                segment,
                format!("{}年{}月{}日", date.year(), date.month(), date.day()),
                input,
            );
        } else if input == self.triggers.date_en {
            let d = date.day();
            push(
                &mut fifo,
                segment,
                format!("{} {}, {}", month_en(date.month()), ordinal(d), date.year()),
                input,
            );
            push(
                &mut fifo,
                segment,
                format!("{} {} {}", d, month_en(date.month()), date.year()),
                input,
            );
        } else {
            return None;
        }

        if fifo.is_empty() {
            None
        } else {
            Some(Box::new(fifo))
        }
    }
}
