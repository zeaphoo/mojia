use crate::candidate::CandidateList;
use crate::context::Context;
use crate::key_event::KeyEvent;
use crate::segmentation::Segmentation;
use crate::translation::Translation;

/// Result of processing a key event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessResult {
    /// Key was rejected — let the OS handle it (stops processing chain).
    Rejected,
    /// Key was accepted and consumed (stops processing chain).
    Accepted,
    /// Key was not handled — pass to the next processor.
    Noop,
}

/// A Processor handles key events with access to the engine context.
pub trait Processor: std::fmt::Debug + Send + Sync {
    fn process_key_event(&self, key_event: &KeyEvent, ctx: &mut Context) -> ProcessResult;
}

/// A Segmentor breaks input into meaningful segments.
pub trait Segmentor: std::fmt::Debug + Send + Sync {
    fn proceed(&self, segmentation: &mut Segmentation) -> bool;
}

/// A Translator queries a segment's input and produces candidates.
pub trait Translator: std::fmt::Debug + Send + Sync {
    fn query(&self, input: &str, segment: &crate::segmentation::Segment)
        -> Option<Box<dyn Translation>>;
}

/// A Filter transforms/ranks candidates.
pub trait Filter: std::fmt::Debug + Send + Sync {
    fn apply(
        &self,
        translation: Box<dyn Translation>,
        candidates: &CandidateList,
    ) -> Box<dyn Translation>;
    fn applies_to_segment(&self, segment: &crate::segmentation::Segment) -> bool {
        let _ = segment;
        true
    }
}
