use std::collections::HashMap;
use std::sync::OnceLock;

use crate::processor::{Filter, Processor, Segmentor, Translator};
use crate::ticket::Ticket;

pub type ProcessorFactory = fn(Ticket) -> Box<dyn Processor>;
pub type SegmentorFactory = fn(Ticket) -> Box<dyn Segmentor>;
pub type TranslatorFactory = fn(Ticket) -> Box<dyn Translator>;
pub type FilterFactory = fn(Ticket) -> Box<dyn Filter>;

pub struct Registry {
    processors: HashMap<String, ProcessorFactory>,
    segmentors: HashMap<String, SegmentorFactory>,
    translators: HashMap<String, TranslatorFactory>,
    filters: HashMap<String, FilterFactory>,
}

static REGISTRY: OnceLock<parking_lot::RwLock<Registry>> = OnceLock::new();

fn registry_lock() -> &'static parking_lot::RwLock<Registry> {
    REGISTRY.get_or_init(|| {
        parking_lot::RwLock::new(Registry {
            processors: HashMap::new(),
            segmentors: HashMap::new(),
            translators: HashMap::new(),
            filters: HashMap::new(),
        })
    })
}

impl Registry {
    pub fn instance() -> &'static parking_lot::RwLock<Registry> {
        registry_lock()
    }

    pub fn register_processor(&mut self, name: &str, factory: ProcessorFactory) {
        self.processors.insert(name.to_string(), factory);
    }

    pub fn register_segmentor(&mut self, name: &str, factory: SegmentorFactory) {
        self.segmentors.insert(name.to_string(), factory);
    }

    pub fn register_translator(&mut self, name: &str, factory: TranslatorFactory) {
        self.translators.insert(name.to_string(), factory);
    }

    pub fn register_filter(&mut self, name: &str, factory: FilterFactory) {
        self.filters.insert(name.to_string(), factory);
    }

    pub fn create_processor(&self, name: &str, ticket: Ticket) -> Option<Box<dyn Processor>> {
        self.processors.get(name).map(|f| f(ticket))
    }

    pub fn create_segmentor(&self, name: &str, ticket: Ticket) -> Option<Box<dyn Segmentor>> {
        self.segmentors.get(name).map(|f| f(ticket))
    }

    pub fn create_translator(&self, name: &str, ticket: Ticket) -> Option<Box<dyn Translator>> {
        self.translators.get(name).map(|f| f(ticket))
    }

    pub fn create_filter(&self, name: &str, ticket: Ticket) -> Option<Box<dyn Filter>> {
        self.filters.get(name).map(|f| f(ticket))
    }

    pub fn has_processor(&self, name: &str) -> bool {
        self.processors.contains_key(name)
    }

    pub fn has_segmentor(&self, name: &str) -> bool {
        self.segmentors.contains_key(name)
    }

    pub fn has_translator(&self, name: &str) -> bool {
        self.translators.contains_key(name)
    }

    pub fn has_filter(&self, name: &str) -> bool {
        self.filters.contains_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_singleton() {
        let lock = Registry::instance();
        let reg = lock.read();
        // Initially empty or populated by setup
        let _ = reg.has_processor("speller");
    }

    #[test]
    fn test_register_and_create() {
        let lock = Registry::instance();
        {
            let mut reg = lock.write();
            reg.register_processor("test_proc", |t| {
                Box::new(crate::gear::Speller::new(t))
            });
        }
        {
            let reg = lock.read();
            assert!(reg.has_processor("test_proc"));
            let ticket = Ticket::null();
            let proc = reg.create_processor("test_proc", ticket);
            assert!(proc.is_some());
        }
    }
}
