//! Component system.
//!
//! Mirrors librime's `rime/component.h`.
//!
//! The component system allows registering factory functions for creating
//! engine pipeline components (processors, segmentors, translators, filters)
//! by name, and looking them up at runtime via the Registry.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;

/// A trait for component factories — erased type for storage.
pub trait ComponentBase: Send + Sync {
    fn as_any(&self) -> &dyn std::any::Any;
}

/// A typed component factory that can create instances of T.
pub trait TypedComponent<T>: ComponentBase {
    fn create(&self) -> Box<T>;
}

/// A type-erased component registry.
///
/// Stores component factories keyed by string name.
/// Each factory can create instances of a specific type.
pub struct ComponentRegistry {
    components: HashMap<String, Box<dyn ComponentBase>>,
}

static COMPONENTS: OnceLock<RwLock<ComponentRegistry>> = OnceLock::new();

impl ComponentRegistry {
    pub fn instance() -> &'static RwLock<ComponentRegistry> {
        COMPONENTS.get_or_init(|| {
            RwLock::new(ComponentRegistry {
                components: HashMap::new(),
            })
        })
    }

    /// Register a component by name.
    pub fn register(&mut self, name: &str, component: Box<dyn ComponentBase>) {
        self.components.insert(name.to_string(), component);
    }

    /// Unregister a component.
    pub fn unregister(&mut self, name: &str) {
        self.components.remove(name);
    }

    /// Find a component by name.
    pub fn find(&self, name: &str) -> Option<&Box<dyn ComponentBase>> {
        self.components.get(name)
    }

    /// Find and downcast a component.
    pub fn find_typed<T: 'static>(&self, name: &str) -> Option<&T> {
        self.components
            .get(name)
            .and_then(|comp| comp.as_any().downcast_ref::<T>())
    }
}

/// Concrete component implementation for type T.
/// Wraps a factory function `Fn() -> Box<T>`.
pub struct Component<T: ?Sized> {
    factory: Box<dyn Fn() -> Box<T> + Send + Sync>,
}

impl<T: ?Sized> Component<T> {
    pub fn new(factory: Box<dyn Fn() -> Box<T> + Send + Sync>) -> Self {
        Component { factory }
    }

    pub fn create(&self) -> Box<T> {
        (self.factory)()
    }
}

/// Concrete processor component.
pub struct ProcessorComponent {
    factory: Box<dyn Fn() -> Box<dyn crate::processor::Processor> + Send + Sync>,
}

impl ProcessorComponent {
    pub fn new(
        factory: Box<dyn Fn() -> Box<dyn crate::processor::Processor> + Send + Sync>,
    ) -> Self {
        ProcessorComponent { factory }
    }
}
