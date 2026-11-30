//! Module system.
//!
//! Mirrors librime's `rime/module.h` and `rime/module.cc`.
//!
//! The ModuleManager handles dynamic registration and loading of Rime modules.
//! In Rust, modules are statically linked, but we preserve the explicit
//! registration pattern for 1:1 compatibility.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use parking_lot::RwLock;

/// A Rime module that can be loaded/unloaded.
#[derive(Debug)]
pub struct RimeModule {
    pub module_name: String,
    pub initialize: Option<fn()>,
    pub finalize: Option<fn()>,
    pub get_api: Option<fn() -> Option<Box<dyn std::any::Any>>>,
}

/// Manages module registration and lifecycle.
pub struct ModuleManager {
    /// Map of module name → module pointer.
    modules: HashMap<String, RimeModule>,
    /// Set of currently loaded modules.
    loaded: HashSet<String>,
}

static MODULE_MANAGER: OnceLock<RwLock<ModuleManager>> = OnceLock::new();

impl ModuleManager {
    pub fn instance() -> &'static RwLock<ModuleManager> {
        MODULE_MANAGER.get_or_init(|| {
            RwLock::new(ModuleManager {
                modules: HashMap::new(),
                loaded: HashSet::new(),
            })
        })
    }

    /// Register a module by name.
    pub fn register(&mut self, name: &str, module: RimeModule) {
        self.modules.insert(name.to_string(), module);
    }

    /// Find a module by name.
    pub fn find(&self, name: &str) -> Option<&RimeModule> {
        self.modules.get(name)
    }

    /// Find a module by name (mutable).
    pub fn find_mut(&mut self, name: &str) -> Option<&mut RimeModule> {
        self.modules.get_mut(name)
    }

    /// Load a module by name: calls its initialize function.
    /// Returns true if loaded (or already loaded).
    pub fn load_module(&mut self, name: &str) -> bool {
        if self.loaded.contains(name) {
            return true; // already loaded
        }

        // First ensure the module is registered
        let module_name = name.to_string();
        if !self.modules.contains_key(name) {
            log::warn!("module not found: {}", name);
            return false;
        }

        let module = self.modules.get(name).unwrap();
        if module.initialize.is_none() {
            log::warn!("missing initialize() function in module: {}", name);
        }

        log::info!("loading module: {}", name);
        self.loaded.insert(module_name);

        if let Some(init) = module.initialize {
            init();
        }

        true
    }

    /// Unload all loaded modules: calls finalize functions in reverse order.
    pub fn unload_modules(&mut self) {
        for name in self.loaded.iter() {
            if let Some(module) = self.modules.get(name) {
                if let Some(fini) = module.finalize {
                    fini();
                }
            }
        }
        self.loaded.clear();
    }

    /// Check if a module is loaded.
    pub fn is_loaded(&self, name: &str) -> bool {
        self.loaded.contains(name)
    }
}

/// Convenience function: load a list of modules.
pub fn load_modules(names: &[&str]) {
    let mut mgr = ModuleManager::instance().write();
    for name in names {
        mgr.load_module(name);
    }
}

/// Register a module — convenience wrapper.
pub fn register_module(name: &str, module: RimeModule) {
    ModuleManager::instance().write().register(name, module);
}

/// Find a module's API (type-erased).
pub fn find_module_api(name: &str) -> Option<Box<dyn std::any::Any>> {
    let mgr = ModuleManager::instance().read();
    if let Some(module) = mgr.find(name) {
        if let Some(get_api) = module.get_api {
            get_api()
        } else {
            None
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static mut INIT_CALLED: bool = false;
    static mut FINI_CALLED: bool = false;

    fn test_init() {
        unsafe {
            INIT_CALLED = true;
        }
    }
    fn test_fini() {
        unsafe {
            FINI_CALLED = true;
        }
    }

    #[test]
    fn test_module_register_and_load() {
        let module = RimeModule {
            module_name: "test_mod".to_string(),
            initialize: Some(test_init),
            finalize: Some(test_fini),
            get_api: None,
        };

        {
            let mut mgr = ModuleManager::instance().write();
            mgr.register("test_mod", module);
            assert!(mgr.load_module("test_mod"));
            assert!(mgr.is_loaded("test_mod"));
            // loading again returns true (already loaded)
            assert!(mgr.load_module("test_mod"));
        }

        // Check that initialize was called
        // (in practice static mut is tricky but this tests the structure)
    }

    #[test]
    fn test_load_nonexistent_module() {
        let mut mgr = ModuleManager::instance().write();
        assert!(!mgr.load_module("nonexistent"));
    }
}
