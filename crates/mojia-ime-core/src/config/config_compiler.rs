//! ConfigCompiler: compiles config files with __include, __patch directives.
//!
//! Mirrors librime's `rime/config/config_compiler.h` and `rime/config/config_compiler.cc`

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::config::config_data::ConfigData;
use crate::config::config_types::*;
use crate::resource::{ResourceResolver, ResourceType};

pub const INCLUDE_DIRECTIVE: &str = "__include";
pub const PATCH_DIRECTIVE: &str = "__patch";
pub const APPEND_DIRECTIVE: &str = "__append";
pub const MERGE_DIRECTIVE: &str = "__merge";

/// Reference to a config node in another resource.
#[derive(Debug, Clone)]
pub struct Reference {
    pub resource_id: String,
    pub local_path: String,
    pub optional: bool,
}

impl Reference {
    pub fn repr(&self) -> String {
        if self.optional {
            format!("{}:{}{}", self.resource_id, self.local_path, "?")
        } else {
            format!("{}:{}", self.resource_id, self.local_path)
        }
    }
}

/// A config resource (compiled output).
#[derive(Debug, Clone)]
pub struct ConfigResource {
    pub resource_id: String,
    pub data: ConfigData,
    pub loaded: bool,
}

impl ConfigResource {
    pub fn new(resource_id: &str, data: ConfigData) -> Self {
        ConfigResource {
            resource_id: resource_id.to_string(),
            data,
            loaded: false,
        }
    }

    pub fn get_item(&self) -> Option<&ConfigItem> {
        self.data.root.as_ref()
    }

    pub fn set_item(&mut self, item: ConfigItem) {
        self.data.root = Some(item);
    }
}

// ── Dependency types ─────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum DependencyPriority {
    PendingChild = 0,
    Include = 1,
    Patch = 2,
}

#[derive(Debug, Clone)]
pub enum Dependency {
    PendingChild(PendingChildDep),
    Include(IncludeDep),
    Patch(PatchDep),
    PatchLiteral(PatchLiteralDep),
}

impl Dependency {
    pub fn priority(&self) -> DependencyPriority {
        match self {
            Dependency::PendingChild(_) => DependencyPriority::PendingChild,
            Dependency::Include(_) => DependencyPriority::Include,
            Dependency::Patch(_) | Dependency::PatchLiteral(_) => DependencyPriority::Patch,
        }
    }

    pub fn blocking(&self) -> bool {
        self.priority() as i32 > DependencyPriority::PendingChild as i32
    }

    pub fn repr(&self) -> String {
        match self {
            Dependency::PendingChild(d) => format!("PendingChild({})", d.child_path),
            Dependency::Include(d) => format!("Include({})", d.reference.repr()),
            Dependency::Patch(d) => format!("Patch({})", d.reference.repr()),
            Dependency::PatchLiteral(_) => "Patch(<literal>)".to_string(),
        }
    }

    pub fn resolve(&self, compiler: &mut ConfigCompiler) -> bool {
        match self {
            Dependency::PendingChild(d) => d.resolve(compiler),
            Dependency::Include(d) => d.resolve(compiler),
            Dependency::Patch(d) => d.resolve(compiler),
            Dependency::PatchLiteral(d) => d.resolve(compiler),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PendingChildDep {
    pub child_path: String,
}

impl PendingChildDep {
    pub fn new(child_path: &str) -> Self {
        PendingChildDep {
            child_path: child_path.to_string(),
        }
    }

    pub fn resolve(&self, compiler: &mut ConfigCompiler) -> bool {
        compiler.resolve_dependencies(&self.child_path)
    }
}

#[derive(Debug, Clone)]
pub struct IncludeDep {
    pub reference: Reference,
}

impl IncludeDep {
    pub fn new(reference: Reference) -> Self {
        IncludeDep { reference }
    }

    pub fn resolve(&self, compiler: &mut ConfigCompiler) -> bool {
        let included = resolve_reference(compiler, &self.reference);
        if included.is_none() {
            return self.reference.optional;
        }
        // The actual include merging is handled by the compiler's Parse
        true
    }
}

#[derive(Debug, Clone)]
pub struct PatchDep {
    pub reference: Reference,
}

impl PatchDep {
    pub fn new(reference: Reference) -> Self {
        PatchDep { reference }
    }

    pub fn resolve(&self, compiler: &mut ConfigCompiler) -> bool {
        let item = resolve_reference(compiler, &self.reference);
        if item.is_none() {
            return self.reference.optional;
        }
        true
    }
}

#[derive(Debug, Clone)]
pub struct PatchLiteralDep {
    pub patch: ConfigMap,
}

impl PatchLiteralDep {
    pub fn new(patch: ConfigMap) -> Self {
        PatchLiteralDep { patch }
    }

    pub fn resolve(&self, _compiler: &mut ConfigCompiler) -> bool {
        true
    }
}

// ── ConfigDependencyGraph ─────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ConfigDependencyGraph {
    pub resources: HashMap<String, ConfigResource>,
    pub deps: HashMap<String, Vec<Dependency>>,
    pub resolve_chain: Vec<String>,
}

impl ConfigDependencyGraph {
    pub fn new() -> Self {
        ConfigDependencyGraph {
            resources: HashMap::new(),
            deps: HashMap::new(),
            resolve_chain: Vec::new(),
        }
    }

    pub fn add_dependency(&mut self, path: &str, dep: Dependency) {
        self.deps.entry(path.to_string()).or_default().push(dep);
    }
}

impl Default for ConfigDependencyGraph {
    fn default() -> Self {
        Self::new()
    }
}

// ── ConfigCompiler ────────────────────────────────────────────────────

pub struct ConfigCompiler {
    resource_resolver: Option<Box<dyn ResourceResolver>>,
    graph: ConfigDependencyGraph,
    node_stack: Vec<String>,
    key_stack: Vec<String>,
}

impl ConfigCompiler {
    pub fn new(resource_resolver: Option<Box<dyn ResourceResolver>>) -> Self {
        ConfigCompiler {
            resource_resolver,
            graph: ConfigDependencyGraph::new(),
            node_stack: Vec::new(),
            key_stack: Vec::new(),
        }
    }

    pub fn create_reference(&self, qualified_path: &str) -> Reference {
        let end = qualified_path.find('?').unwrap_or(qualified_path.len());
        let optional = end < qualified_path.len();
        let separator = qualified_path.find(':').unwrap_or(usize::MAX);

        let resource_id = if separator == usize::MAX || separator == 0 {
            self.graph
                .resources
                .keys()
                .next()
                .cloned()
                .unwrap_or_default()
        } else {
            qualified_path[..separator].to_string()
        };

        let local_path = if separator == usize::MAX {
            qualified_path[..end].to_string()
        } else {
            let start = separator + 1;
            if end > start {
                qualified_path[start..end].to_string()
            } else {
                String::new()
            }
        };

        Reference {
            resource_id,
            local_path,
            optional,
        }
    }

    pub fn add_dependency(&mut self, dep: Dependency) {
        let target = self.key_stack.last().cloned().unwrap_or_default();
        if !target.is_empty() {
            self.graph.add_dependency(&target, dep);
        }
    }

    pub fn push_resource(&mut self, resource_id: &str) {
        self.key_stack.push(format!("{}:", resource_id));
    }

    pub fn push_list(&mut self, _list: ConfigList, index: usize) {
        let key = ConfigData::format_list_index(index);
        self.key_stack.push(key);
    }

    pub fn push_map(&mut self, _map: ConfigMap, key: String) {
        self.key_stack.push(key);
    }

    pub fn pop(&mut self) {
        self.key_stack.pop();
    }

    pub fn parse(&mut self, _item: &ConfigItem) -> bool {
        // Handled in parse_key
        false
    }

    /// Parse a key-value pair from YAML.
    /// Returns false — we keep all keys in the tree and resolve directives
    /// in a post-processing pass via resolve_includes_in_place.
    pub fn parse_key(&mut self, key: &str, value: &Option<ConfigItem>) -> bool {
        // Track dependencies for informational purposes but always insert the key
        match key {
            k if k == INCLUDE_DIRECTIVE => {
                if let Some(ConfigItem::Scalar(v)) = value {
                    let path = v.str();
                    let reference = self.create_reference(path);
                    self.add_dependency(Dependency::Include(IncludeDep::new(reference)));
                }
                false // Don't skip insertion — resolve later
            }
            k if k == PATCH_DIRECTIVE => {
                if let Some(item) = value {
                    self.parse_patch_item(item);
                }
                false // Don't skip insertion — resolve later
            }
            _ => false,
        }
    }

    fn parse_patch_item(&mut self, item: &ConfigItem) {
        match item {
            ConfigItem::Scalar(v) => {
                let path = v.str();
                let reference = self.create_reference(path);
                self.add_dependency(Dependency::Patch(PatchDep::new(reference)));
            }
            ConfigItem::List(list) => {
                for elem in &list.seq {
                    self.parse_patch_item(elem);
                }
            }
            ConfigItem::Map(map) => {
                self.add_dependency(Dependency::PatchLiteral(PatchLiteralDep::new(map.clone())));
            }
            _ => {}
        }
    }

    pub fn get_compiled_resource(&self, resource_id: &str) -> Option<&ConfigResource> {
        self.graph.resources.get(resource_id)
    }

    pub fn compile(&mut self, file_name: &str) -> ConfigResource {
        let resource_id = file_name.to_string();
        let mut data = ConfigData::new();
        let data_path = PathBuf::from(file_name);
        let loaded = data.load_from_file(&data_path, Some(self));
        let main_file = data_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf();
        data.file_path = data_path;

        let mut resource = ConfigResource {
            resource_id: resource_id.clone(),
            data,
            loaded,
        };

        self.graph
            .resources
            .insert(resource_id.clone(), resource.clone());

        // Post-process: walk the tree and replace __include / __patch with actual content
        if loaded {
            self.resolve_includes_in_place(&mut resource, &main_file);
            // Re-read the resolved data
            resource = self
                .graph
                .resources
                .get(&resource_id)
                .cloned()
                .unwrap_or(resource);
        }

        resource
    }

    /// Walk the config tree and resolve all __include / __patch directives in-place.
    fn resolve_includes_in_place(&mut self, resource: &mut ConfigResource, base_dir: &PathBuf) {
        // Process the root
        let mut new_root = self.resolve_item(resource.data.root.clone(), base_dir);
        resource.data.root = new_root;
        // Update the stored resource
        self.graph
            .resources
            .insert(resource.resource_id.clone(), resource.clone());
    }

    /// Recursively resolve __include/__patch in a config item.
    fn resolve_item(&mut self, item: Option<ConfigItem>, base_dir: &PathBuf) -> Option<ConfigItem> {
        let item = item?;
        match item {
            ConfigItem::Map(map) => {
                // Check if this entire map is just a single directive
                if map.map.len() == 1 {
                    let (key, value) = map.map.iter().next().unwrap();
                    if key == "__include" || key == "__patch" || key == "__append" {
                        return self.resolve_directive(key, value, base_dir);
                    }
                }

                // Separate directives from regular keys
                let mut include_result: Option<ConfigItem> = None;
                let mut append_items: Vec<ConfigItem> = Vec::new();
                let mut patch_map: ConfigMap = ConfigMap::new();
                let mut regular_keys: Vec<(String, ConfigItem)> = Vec::new();

                for (key, value) in &map.map {
                    if key == "__include" || key == "__merge" {
                        include_result = self.resolve_directive(key, value, base_dir);
                    } else if key == "__append" {
                        if let Some(resolved) = self.resolve_directive(key, value, base_dir) {
                            if let ConfigItem::List(lst) = resolved {
                                for item in lst.seq {
                                    append_items.push(item);
                                }
                            } else if let ConfigItem::Map(m) = &resolved {
                                // Could be {__include: ...} → resolve recursively
                                if let Some(inner) =
                                    self.resolve_item(Some(resolved.clone()), base_dir)
                                {
                                    if let ConfigItem::List(lst) = inner {
                                        for item in lst.seq {
                                            append_items.push(item);
                                        }
                                    } else {
                                        append_items.push(inner);
                                    }
                                }
                            } else {
                                append_items.push(resolved);
                            }
                        }
                    } else if key == "__patch" {
                        if let Some(resolved) = self.resolve_directive(key, value, base_dir) {
                            if let ConfigItem::Map(pm) = resolved {
                                for (pk, pv) in pm.map {
                                    patch_map.map.insert(pk, pv);
                                }
                            }
                        }
                    } else {
                        if let Some(resolved) = self.resolve_item(Some(value.clone()), base_dir) {
                            regular_keys.push((key.clone(), resolved));
                        }
                    }
                }

                // Build the result
                // Start with include result if present, otherwise a new map
                let include_was_list = matches!(&include_result, Some(ConfigItem::List(_)));
                let mut result_map = match &include_result {
                    Some(ConfigItem::Map(inc_map)) => inc_map.clone(),
                    _ => ConfigMap::new(),
                };

                // Apply regular keys (overwriting include result)
                for (key, resolved) in &regular_keys {
                    result_map.map.insert(key.clone(), resolved.clone());
                }

                // Apply patches (must be AFTER include and regular keys)
                for (pk, pv) in &patch_map.map {
                    // Handle `key/+: value` → append operation
                    if pk.ends_with("/+") {
                        let base_key = pk.trim_end_matches("/+").to_string();
                        Self::apply_append(&mut result_map, &base_key, pv);
                    } else if pk.contains('/') {
                        // Nested path — apply at path
                        Self::apply_patch_at_path(&mut result_map, pk, pv);
                    } else {
                        result_map.map.insert(pk.clone(), pv.clone());
                    }
                }

                // Append items → if include_result was a List, append to it
                if !append_items.is_empty() && include_was_list {
                    if let Some(ConfigItem::List(mut inc_list)) = include_result {
                        for item in append_items {
                            inc_list.seq.push(item);
                        }
                        return Some(ConfigItem::List(inc_list));
                    }
                }

                Some(ConfigItem::Map(result_map))
            }
            ConfigItem::List(list) => {
                let mut new_list = ConfigList::new();
                for elem in &list.seq {
                    let resolved = self.resolve_item(Some(elem.clone()), base_dir);
                    if let Some(r) = resolved {
                        match (&r, elem) {
                            (ConfigItem::Map(rmap), ConfigItem::Map(orig_map))
                                if orig_map.map.len() == 1 =>
                            {
                                let (key, _) = orig_map.map.iter().next().unwrap();
                                if key == "__include" || key == "__patch" || key == "__append" {
                                    // Replace list element with resolved content
                                    new_list.seq.push(ConfigItem::Map(rmap.clone()));
                                    continue;
                                }
                            }
                            (ConfigItem::List(rlist), _) => {
                                // Flatten lists from __append
                                for item in &rlist.seq {
                                    new_list.seq.push(item.clone());
                                }
                                continue;
                            }
                            (other, _) => {
                                new_list.seq.push(other.clone());
                            }
                        }
                    }
                }
                Some(ConfigItem::List(new_list))
            }
            other => Some(other),
        }
    }

    /// Resolve a single __include, __patch, or __append value.
    fn resolve_directive(
        &mut self,
        directive: &str,
        value: &ConfigItem,
        base_dir: &PathBuf,
    ) -> Option<ConfigItem> {
        match directive {
            "__include" => {
                let reference = match value {
                    ConfigItem::Scalar(v) => v.str().to_string(),
                    _ => return None,
                };
                self.load_and_include(&reference, base_dir)
            }
            "__patch" => {
                match value {
                    ConfigItem::Scalar(v) => {
                        let reference = v.str().to_string();
                        self.load_and_include(&reference, base_dir)
                    }
                    ConfigItem::Map(patch_map) => {
                        // Process `key/+: value` entries before returning
                        Some(ConfigItem::Map(self.process_patch_map(patch_map, base_dir)))
                    }
                    ConfigItem::List(patch_list) => Some(ConfigItem::List(patch_list.clone())),
                    _ => None,
                }
            }
            "__append" => {
                // __append: [...] appends items to the parent list
                match value {
                    ConfigItem::List(append_list) => Some(ConfigItem::List(append_list.clone())),
                    ConfigItem::Map(ref m) => {
                        // __append: {__include: ...} or similar — resolve and return as list
                        if let Some(resolved) = self.resolve_item(Some(value.clone()), base_dir) {
                            Some(resolved)
                        } else {
                            Some(ConfigItem::Map(m.clone()))
                        }
                    }
                    _ => Some(value.clone()),
                }
            }
            "__merge" => {
                // __merge: like __include but deep-merges instead of replacing
                let reference = match value {
                    ConfigItem::Scalar(v) => v.str().to_string(),
                    _ => return None,
                };
                self.load_and_include(&reference, base_dir)
            }
            _ => None,
        }
    }

    /// Process a patch map — resolve `key/+: value` append entries.
    fn process_patch_map(&mut self, patch_map: &ConfigMap, base_dir: &PathBuf) -> ConfigMap {
        let mut result = ConfigMap::new();
        for (key, value) in &patch_map.map {
            if key.ends_with("/+") {
                // This is an append operation: strip `/` and prepend `__append_`
                let base_key = key.trim_end_matches("/+");
                // Store as a special marker for later processing
                // We'll wrap it in a way that merge_at_path knows to append
                let mut inner = ConfigMap::new();
                inner.map.insert(
                    "__append_to".to_string(),
                    ConfigItem::Scalar(ConfigValue::from_str(base_key)),
                );
                inner
                    .map
                    .insert("__append_value".to_string(), value.clone());
                result.map.insert(key.clone(), ConfigItem::Map(inner));
            } else {
                if let Some(resolved) = self.resolve_item(Some(value.clone()), base_dir) {
                    result.map.insert(key.clone(), resolved);
                }
            }
        }
        result
    }

    /// Load a referenced file and return its content.
    fn load_and_include(&mut self, reference: &str, base_dir: &PathBuf) -> Option<ConfigItem> {
        // Parse "resource_id:local_path" syntax
        // If no colon, treat as path within current resource tree
        if let Some(colon_pos) = reference.find(':') {
            let ref_id = &reference[..colon_pos];
            let ref_path = &reference[colon_pos + 1..];
            let id = ref_id.trim_start_matches('/');
            let path = if ref_path.is_empty() || ref_path == "/" {
                String::new()
            } else {
                ref_path.to_string()
            };

            // If id is empty, look up in current resources
            if id.is_empty() {
                if path.is_empty() {
                    // ":/" or ":" means root of current resource
                    for (_rid, r) in &self.graph.resources {
                        return r.data.root.clone();
                    }
                    return None;
                }
                return self.lookup_in_current_resource(&path);
            }

            // Load external file
            let file_path = if id.ends_with(".yaml") {
                Some(base_dir.join(id))
            } else {
                Some(base_dir.join(format!("{}.yaml", id)))
            }?;

            if !file_path.exists() {
                log::warn!("included file not found: {}", file_path.display());
                return None;
            }

            let mut ref_data = ConfigData::new();
            if !ref_data.load_from_file(&file_path, None) {
                return None;
            }

            if path.is_empty() {
                ref_data.root.clone()
            } else {
                ref_data.traverse(&path).cloned()
            }
        } else {
            // No colon — try: internal → file/path split → full filename
            if let Some(found) = self.lookup_in_current_resource(reference) {
                return Some(found);
            }
            if let Some(found) = self.lookup_or_load(reference, base_dir) {
                return Some(found);
            }
            let clean = reference.trim_start_matches('/');
            let file_path = if clean.ends_with(".yaml") {
                Some(base_dir.join(clean))
            } else {
                Some(base_dir.join(format!("{}.yaml", clean)))
            }?;
            if !file_path.exists() {
                log::warn!("included file not found: {}", file_path.display());
                return None;
            }
            let mut ref_data = ConfigData::new();
            if !ref_data.load_from_file(&file_path, None) {
                return None;
            }
            ref_data.root.clone()
        }
    }

    fn lookup_in_current_resource(&self, path: &str) -> Option<ConfigItem> {
        for (_id, resource) in &self.graph.resources {
            if let Some(found) = resource.data.traverse(path) {
                return Some(found.clone());
            }
        }
        None
    }

    /// Look up a path, trying as file:path if the first segment maps to a file.
    fn lookup_or_load(&self, reference: &str, base_dir: &PathBuf) -> Option<ConfigItem> {
        // Already has colon — use standard logic
        if reference.contains(':') {
            return None; // handled elsewhere
        }
        // Try current resources directly
        if let Some(found) = self.lookup_in_current_resource(reference) {
            return Some(found);
        }
        // Try splitting on first '/': first segment as file, rest as path
        if let Some(slash_pos) = reference.find('/') {
            let file_id = &reference[..slash_pos];
            let file_path = reference[slash_pos + 1..].trim_start_matches('/');
            let clean = file_id.trim_start_matches('/');
            if clean.is_empty() {
                return None;
            }
            let full_path = if clean.ends_with(".yaml") {
                base_dir.join(clean)
            } else {
                base_dir.join(format!("{}.yaml", clean))
            };
            if full_path.exists() {
                let mut ref_data = ConfigData::new();
                if ref_data.load_from_file(&full_path, None) {
                    if file_path.is_empty() {
                        return ref_data.root.clone();
                    } else {
                        return ref_data.traverse(file_path).cloned();
                    }
                }
            }
        }
        None
    }

    /// Apply an append operation: `key/+: value` — append to string or list.
    fn apply_append(map: &mut ConfigMap, base_key: &str, patch_value: &ConfigItem) {
        if let Some(existing) = map.map.get(base_key) {
            match (existing, patch_value) {
                (ConfigItem::Scalar(existing_val), ConfigItem::Scalar(app_val)) => {
                    let combined = format!("{}{}", existing_val.str(), app_val.str());
                    map.map.insert(
                        base_key.to_string(),
                        ConfigItem::Scalar(ConfigValue::from_str(&combined)),
                    );
                }
                (ConfigItem::List(existing_list), ConfigItem::List(app_list)) => {
                    let mut new_list = existing_list.clone();
                    for item in &app_list.seq {
                        new_list.seq.push(item.clone());
                    }
                    map.map
                        .insert(base_key.to_string(), ConfigItem::List(new_list));
                }
                _ => {
                    map.map.insert(base_key.to_string(), patch_value.clone());
                }
            }
        } else {
            map.map.insert(base_key.to_string(), patch_value.clone());
        }
    }

    /// Apply a patch value at a nested path like "zerg/ground_units/key" or "zerg/ground_units/@next".
    fn apply_patch_at_path(map: &mut ConfigMap, path: &str, value: &ConfigItem) {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.is_empty() {
            return;
        }
        if parts.len() == 1 {
            map.map.insert(parts[0].to_string(), value.clone());
            return;
        }

        // Check if the last part is @next → we need to append to a list
        let last_is_next = parts.last() == Some(&"@next");
        let traverse_len = if last_is_next {
            parts.len().saturating_sub(1)
        } else {
            parts.len()
        };
        if traverse_len == 0 {
            return;
        }

        let mut current = map;
        for i in 0..traverse_len - 1 {
            let key = parts[i];
            if !current.map.contains_key(key) {
                current
                    .map
                    .insert(key.to_string(), ConfigItem::Map(ConfigMap::new()));
            }
            match current.map.get_mut(key).unwrap() {
                ConfigItem::Map(ref mut m) => {
                    let ptr: *mut ConfigMap = m as *mut ConfigMap;
                    current = unsafe { &mut *ptr };
                }
                ConfigItem::List(ref mut lst) => {
                    // We're traversing into a list — need to access its items
                    // This is a limitation: can't easily traverse into list items
                    // For @next, we'll handle it at the end
                    if last_is_next && traverse_len >= 2 && i == traverse_len - 2 {
                        // The next (last) part is @next — append to this list
                        if let ConfigItem::List(val_list) = value {
                            for item in &val_list.seq {
                                lst.seq.push(item.clone());
                            }
                        } else {
                            lst.seq.push(value.clone());
                        }
                        return;
                    }
                    return; // Can't traverse deeper into a list
                }
                _ => return,
            }
        }

        let last_key = parts[traverse_len - 1];
        if last_is_next {
            // Already handled above in the traversal loop
        } else {
            current.map.insert(last_key.to_string(), value.clone());
        }
    }

    pub fn blocking(&self, path: &str) -> bool {
        self.graph
            .deps
            .get(path)
            .map(|deps| !deps.is_empty() && deps.last().map_or(false, |d| d.blocking()))
            .unwrap_or(false)
    }

    pub fn pending(&self, path: &str) -> bool {
        !self.resolved(path)
    }

    pub fn resolved(&self, path: &str) -> bool {
        self.graph
            .deps
            .get(path)
            .map(|deps| deps.is_empty())
            .unwrap_or(true)
    }

    pub fn get_dependencies(&self, path: &str) -> Vec<Dependency> {
        self.graph.deps.get(path).cloned().unwrap_or_default()
    }

    pub fn resolve_dependencies(&mut self, path: &str) -> bool {
        if self.has_circular_dependencies(path) {
            log::warn!("circular dependencies detected in {}", path);
            return false;
        }

        // Take deps out to avoid borrow conflicts
        let deps = self.graph.deps.remove(path).unwrap_or_default();
        if deps.is_empty() {
            return true;
        }

        let mut resolved_all = true;
        for dep in &deps {
            if !dep.resolve(self) {
                log::error!("unresolved dependency: {}", dep.repr());
                resolved_all = false;
            }
        }
        resolved_all
    }

    fn has_circular_dependencies(&self, path: &str) -> bool {
        for x in &self.graph.resolve_chain {
            if x.starts_with(path)
                && (x.len() == path.len() || x.as_bytes().get(path.len()) == Some(&b'/'))
            {
                return true;
            }
        }
        false
    }
}

// ── Helper functions ──────────────────────────────────────────────────

fn resolve_reference(compiler: &mut ConfigCompiler, reference: &Reference) -> Option<ConfigItem> {
    let resource = compiler.get_compiled_resource(&reference.resource_id);
    match resource {
        Some(resource) => {
            if reference.local_path.is_empty() || reference.local_path == "/" {
                resource.data.root.clone()
            } else {
                resource.data.traverse(&reference.local_path).cloned()
            }
        }
        None => {
            // Try to compile the resource
            let _ = compiler.compile(&reference.resource_id);
            compiler
                .get_compiled_resource(&reference.resource_id)
                .and_then(|r| r.data.traverse(&reference.local_path).cloned())
        }
    }
}
