//! Native lunar translator (rime-ice `lunar.lua`).

use std::sync::Arc;

use chrono::Datelike;

use crate::candidate::Candidate;
use crate::processor::Translator;
use crate::segmentation::Segment;
use crate::ticket::Ticket;
use crate::translation::{FifoTranslation, Translation};

use super::lunar;

#[derive(Debug)]
pub struct LunarTranslator {
    ticket: Ticket,
    pub trigger: String,
    pub template: String,
}

impl LunarTranslator {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            trigger: "nl".into(),
            template: "{干支年}{生肖}年{俗称农历月}{农历日}".into(),
        }
    }

    pub fn with_config(ticket: Ticket, trigger: &str, template: &str) -> Self {
        Self {
            ticket,
            trigger: trigger.to_string(),
            template: template.to_string(),
        }
    }
}

impl Translator for LunarTranslator {
    fn query(&self, input: &str, segment: &Segment) -> Option<Box<dyn Translation>> {
        let (lunar, weekday) = if input == self.trigger {
            lunar::today_lunar()?
        } else if let Some(rest) = input.strip_prefix('N') {
            if rest.len() == 8 && rest.chars().all(|c| c.is_ascii_digit()) {
                let year: i32 = rest[0..4].parse().ok()?;
                let month: u32 = rest[4..6].parse().ok()?;
                let day: u32 = rest[6..8].parse().ok()?;
                lunar::lunar_for_date(year, month, day)?
            } else {
                return None;
            }
        } else {
            return None;
        };

        let (text, weekday_name) = lunar::format_lunar(&lunar, &self.template, weekday);
        let mut candidate = Candidate::new_simple(
            "lunar",
            segment.start,
            segment.end,
            &text,
            &weekday_name,
            input,
        );
        candidate.quality = 99_999.0;

        let mut fifo = FifoTranslation::new();
        fifo.append(Arc::new(candidate));
        Some(Box::new(fifo))
    }
}
