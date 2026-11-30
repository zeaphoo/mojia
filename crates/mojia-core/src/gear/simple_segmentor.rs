//! SimpleSegmentor: simple table-based input segmentor.
//!
//! Mirrors librime's rime::SimpleSegmentor.
//!
//! Creates segments for table-based input (e.g., cangjie, wubi).
//! Matches input against known code lengths from the table.

use crate::processor::Segmentor;
use crate::segmentation::{Segment, Segmentation};
use crate::ticket::Ticket;

#[derive(Debug)]
pub struct SimpleSegmentor {
    ticket: Ticket,
    code_length: usize,
}

impl SimpleSegmentor {
    pub fn new(ticket: Ticket) -> Self {
        SimpleSegmentor {
            ticket,
            code_length: 4,
        }
    }

    pub fn new_with_code_length(ticket: Ticket, code_length: usize) -> Self {
        SimpleSegmentor {
            ticket,
            code_length,
        }
    }
}

impl Segmentor for SimpleSegmentor {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool {
        let input = segmentation.input();
        if input.is_empty() {
            return false;
        }

        let start_pos = segmentation.get_current_start_position();
        if start_pos >= input.len() {
            return false;
        }

        // For table-based input, segment by code length
        let end = (start_pos + self.code_length).min(input.len());
        let segment = Segment::new(start_pos, end);
        segmentation.add_segment(segment);
        true
    }
}
