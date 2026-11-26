//! Config compiler plugins.
//!
//! Mirrors librime's `rime/config/plugins.h` and individual plugin .cc files.
//!
//! These plugins hook into the config compilation pipeline:
//! - AutoPatchConfigPlugin: auto-patches .schema.yaml with .custom.yaml
//! - DefaultConfigPlugin: injects default menu/navigator/selector into schemas
//! - LegacyPresetConfigPlugin: handles legacy import_preset directives
//! - LegacyDictionaryConfigPlugin: handles legacy dictionary config
//! - BuildInfoPlugin: adds build version and timestamp metadata
//! - SaveOutputPlugin: saves compiled config to staging directory

use crate::config::config_compiler::{ConfigCompiler, ConfigResource, PATCH_DIRECTIVE};
use crate::config::config_types::*;
use crate::resource::{ResourceResolver, ResourceType};

/// A plugin that hooks into the config compilation process.
pub trait ConfigCompilerPlugin: Send + Sync {
    /// Called after compiling a resource (before linking).
    fn review_compile_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true
    }

    /// Called after linking a resource.
    fn review_link_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true
    }
}

// ── AutoPatchConfigPlugin ─────────────────────────────────────────────

/// Auto-patches .schema.yaml files by including their .custom.yaml counterpart.
///
/// Mirrors librime's `rime/config/auto_patch_config_plugin.cc`.
pub struct AutoPatchConfigPlugin;

impl AutoPatchConfigPlugin {
    pub fn new() -> Self {
        AutoPatchConfigPlugin
    }

    fn remove_suffix(input: &str, suffix: &str) -> String {
        if input.ends_with(suffix) {
            input[..input.len() - suffix.len()].to_string()
        } else {
            input.to_string()
        }
    }
}

impl ConfigCompilerPlugin for AutoPatchConfigPlugin {
    fn review_compile_output(
        &self,
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
    ) -> bool {
        if resource.resource_id.ends_with(".custom") {
            return true;
        }

        // skip auto-patch if there is already an explicit `__patch` at the root node
        let root_path = format!("{}:", resource.resource_id);
        let deps = compiler.get_dependencies(&root_path);
        if !deps.is_empty() {
            if let Some(last) = deps.last() {
                if last.priority() as i32 >= 2 {
                    // kPatch priority
                    return true;
                }
            }
        }

        let patch_resource_id =
            Self::remove_suffix(&resource.resource_id, ".schema") + ".custom";

        log::info!(
            "auto-patch {}:/__patch: {}:/patch?",
            resource.resource_id,
            patch_resource_id
        );

        compiler.push_resource(&resource.resource_id);
        // Add a patch dependency referencing the custom file
        compiler.add_dependency(
            crate::config::config_compiler::Dependency::Patch(
                crate::config::config_compiler::PatchDep::new(
                    crate::config::config_compiler::Reference {
                        resource_id: patch_resource_id,
                        local_path: "patch".to_string(),
                        optional: true,
                    },
                ),
            ),
        );
        compiler.pop();

        true
    }

    fn review_link_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true
    }
}

// ── DefaultConfigPlugin ───────────────────────────────────────────────

/// Injects default sections (menu, navigator, selector) from "default" config
/// into schema files.
///
/// Mirrors librime's `rime/config/default_config_plugin.cc`.
pub struct DefaultConfigPlugin;

impl DefaultConfigPlugin {
    pub fn new() -> Self {
        DefaultConfigPlugin
    }
}

impl ConfigCompilerPlugin for DefaultConfigPlugin {
    fn review_link_output(
        &self,
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
    ) -> bool {
        if !resource.resource_id.ends_with(".schema") {
            return true;
        }

        // Include default sections: menu, navigator, selector
        let sections = ["menu", "navigator", "selector"];

        for section in &sections {
            let reference = crate::config::config_compiler::Reference {
                resource_id: "default".to_string(),
                local_path: section.to_string(),
                optional: true,
            };

            let include_dep = crate::config::config_compiler::Dependency::Include(
                crate::config::config_compiler::IncludeDep::new(reference),
            );

            // The target in the resource will be overlaid with default
            // This is a simplified version — in C++ librime, this uses COW refs.
            if !include_dep.resolve(compiler) {
                log::error!(
                    "failed to include section {} from default into {}",
                    section,
                    resource.resource_id
                );
                return false;
            }
        }

        true
    }
}

// ── LegacyPresetConfigPlugin ──────────────────────────────────────────

/// Handles legacy `import_preset` directives in config files.
///
/// These directives (key_binder/import_preset, punctuator/import_preset,
/// recognizer/import_preset) allow schemas to import preset sections from
/// other config files.
///
/// Mirrors librime's `rime/config/legacy_preset_config_plugin.cc`.
pub struct LegacyPresetConfigPlugin;

impl LegacyPresetConfigPlugin {
    pub fn new() -> Self {
        LegacyPresetConfigPlugin
    }

    /// Resolve an import_preset for a given section path in the resource.
    fn resolve_import_preset(
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
        section: &str,
    ) -> bool {
        // Check if the section has import_preset
        let preset_key = format!("{}/import_preset", section);
        if let Some(ConfigItem::Scalar(v)) = resource.data.traverse(&preset_key) {
            let preset_config_id = v.str().to_string();
            log::info!(
                "interpreting {}: {}",
                preset_key,
                preset_config_id
            );

            let reference = crate::config::config_compiler::Reference {
                resource_id: preset_config_id,
                local_path: section.to_string(),
                optional: false,
            };

            let include_dep = crate::config::config_compiler::Dependency::Include(
                crate::config::config_compiler::IncludeDep::new(reference),
            );

            if !include_dep.resolve(compiler) {
                log::error!("failed to include section {}", section);
                return false;
            }
        }
        true
    }
}

impl ConfigCompilerPlugin for LegacyPresetConfigPlugin {
    fn review_link_output(
        &self,
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
    ) -> bool {
        if !resource.resource_id.ends_with(".schema") {
            return true;
        }

        let sections = ["key_binder", "punctuator", "recognizer"];
        for section in &sections {
            if !Self::resolve_import_preset(compiler, resource, section) {
                return false;
            }
        }

        true
    }
}

// ── LegacyDictionaryConfigPlugin ──────────────────────────────────────

/// Handles legacy dictionary configuration format.
///
/// NOTE: This is a placeholder for future implementation.
/// In C++ librime, this plugin is also unimplemented.
///
/// Mirrors librime's `rime/config/legacy_dictionary_config_plugin.cc`.
pub struct LegacyDictionaryConfigPlugin;

impl LegacyDictionaryConfigPlugin {
    pub fn new() -> Self {
        LegacyDictionaryConfigPlugin
    }
}

impl ConfigCompilerPlugin for LegacyDictionaryConfigPlugin {
    fn review_compile_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true // unimplemented
    }

    fn review_link_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true // unimplemented
    }
}

// ── BuildInfoPlugin ───────────────────────────────────────────────────

/// Adds build metadata (rime_version, timestamps) to compiled config.
///
/// Mirrors librime's `rime/config/build_info_plugin.cc`.
pub struct BuildInfoPlugin {
    rime_version: String,
}

impl BuildInfoPlugin {
    pub fn new() -> Self {
        BuildInfoPlugin {
            rime_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    pub fn with_version(version: &str) -> Self {
        BuildInfoPlugin {
            rime_version: version.to_string(),
        }
    }
}

impl ConfigCompilerPlugin for BuildInfoPlugin {
    fn review_link_output(
        &self,
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
    ) -> bool {
        // Add build_info section
        let mut build_info = ConfigMap::new();
        build_info.set(
            "rime_version",
            ConfigItem::Scalar(ConfigValue::from_str(&self.rime_version)),
        );

        // Add timestamps for all resources
        let mut timestamps = ConfigMap::new();
        let resources: Vec<String> = compiler
            .get_compiled_resource(&resource.resource_id)
            .into_iter()
            .map(|r| r.resource_id.clone())
            .collect();

        for res_id in &resources {
            if let Some(res) = compiler.get_compiled_resource(res_id) {
                if !res.loaded {
                    log::info!("resource '{}' not loaded.", res_id);
                    timestamps.set(res_id, ConfigItem::Scalar(ConfigValue::from_int(0)));
                } else {
                    let file_path = res.data.file_path();
                    if file_path.as_os_str().is_empty() {
                        log::warn!("resource '{}' is not persisted.", res_id);
                        timestamps.set(res_id, ConfigItem::Scalar(ConfigValue::from_int(0)));
                    } else {
                        // Get file modification time
                        let timestamp = std::fs::metadata(file_path)
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i32)
                            .unwrap_or(0);
                        timestamps.set(
                            res_id,
                            ConfigItem::Scalar(ConfigValue::from_int(timestamp)),
                        );
                    }
                }
            }
        }

        build_info.set("timestamps", ConfigItem::Map(timestamps));

        // Set on the resource data
        if let Some(ConfigItem::Map(map)) = &mut resource.data.root {
            map.set("__build_info", ConfigItem::Map(build_info));
        } else {
            let mut wrapper = ConfigMap::new();
            if let Some(root) = resource.data.root.take() {
                // Preserve existing content by wrapping
                // Actually, we just add __build_info alongside existing content
                if let ConfigItem::Map(mut existing) = root {
                    existing.set("__build_info", ConfigItem::Map(build_info));
                    resource.data.root = Some(ConfigItem::Map(existing));
                } else {
                    wrapper.set("__build_info", ConfigItem::Map(build_info));
                    resource.data.root = Some(ConfigItem::Map(wrapper));
                }
            } else {
                wrapper.set("__build_info", ConfigItem::Map(build_info));
                resource.data.root = Some(ConfigItem::Map(wrapper));
            }
        }

        true
    }
}

// ── SaveOutputPlugin ──────────────────────────────────────────────────

/// Saves compiled config output to the staging directory.
///
/// Mirrors librime's `rime/config/save_output_plugin.cc`.
pub struct SaveOutputPlugin {
    resource_type: ResourceType,
}

impl SaveOutputPlugin {
    pub fn new() -> Self {
        SaveOutputPlugin {
            resource_type: ResourceType {
                name: "compiled_config".to_string(),
                prefix: String::new(),
                suffix: ".yaml".to_string(),
            },
        }
    }
}

impl ConfigCompilerPlugin for SaveOutputPlugin {
    fn review_link_output(
        &self,
        compiler: &mut ConfigCompiler,
        resource: &mut ConfigResource,
    ) -> bool {
        // Save the compiled resource to staging
        let file_path = resource.data.file_path().to_path_buf();
        if !file_path.as_os_str().is_empty() {
            resource.data.save_to_file(&file_path)
        } else {
            // No file path set — skip saving
            true
        }
    }

    fn review_compile_output(
        &self,
        _compiler: &mut ConfigCompiler,
        _resource: &mut ConfigResource,
    ) -> bool {
        true
    }
}
