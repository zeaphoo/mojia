//! Data import: copy rime-ice **data files** into Yunshu's own data directory.
//!
//! This deliberately never copies configuration (`default.yaml`,
//! `*.schema.yaml`, `*.custom.yaml`), Lua scripts or build artifacts. The
//! engine only ever reads Yunshu's data directory, never the source tree.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImportReport {
    pub dicts: usize,
    pub opencc: usize,
    pub skipped: usize,
}

/// Copy dictionaries, custom phrases and OpenCC data from `source` into
/// `<data_dir>/dicts` and `<data_dir>/opencc`.
pub fn import_data(source: &Path, data_dir: &Path, force: bool) -> Result<ImportReport> {
    if !source.is_dir() {
        bail!("source is not a directory: {}", source.display());
    }

    let dicts_dir = data_dir.join("dicts");
    let opencc_dir = data_dir.join("opencc");
    fs::create_dir_all(&dicts_dir)
        .with_context(|| format!("creating {}", dicts_dir.display()))?;
    fs::create_dir_all(&opencc_dir)
        .with_context(|| format!("creating {}", opencc_dir.display()))?;

    let mut report = ImportReport::default();
    walk(
        source,
        source,
        &dicts_dir,
        &opencc_dir,
        force,
        &mut report,
    )?;
    Ok(report)
}

fn walk(
    root: &Path,
    dir: &Path,
    dicts_dir: &Path,
    opencc_dir: &Path,
    force: bool,
    report: &mut ImportReport,
) -> Result<()> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?;

    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .with_context(|| format!("{} is outside {}", path.display(), root.display()))?
            .to_path_buf();

        let file_type = entry
            .file_type()
            .with_context(|| format!("stat {}", path.display()))?;

        if file_type.is_dir() {
            if relative == Path::new("opencc") {
                copy_opencc_tree(&path, opencc_dir, force, report)?;
            } else if relative == Path::new("lua")
                || relative == Path::new("build")
                || relative == Path::new("userdb")
                || relative == Path::new("sync")
                || relative == Path::new(".git")
                || relative.to_string_lossy().ends_with(".userdb")
            {
                // Configuration/plugin/runtime data, not dictionary data.
            } else {
                walk(root, &path, dicts_dir, opencc_dir, force, report)?;
            }
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        // Punctuation and symbol tables are read from the data directory
        // itself (`symbols_v.yaml`, `punctuation.yaml`), not from `dicts/`.
        if is_punct_data_file(&relative) {
            let Some(parent) = dicts_dir.parent() else {
                continue;
            };
            let destination = parent.join(relative.file_name().unwrap_or_default());
            copy_file(&path, &destination, force, report)?;
            continue;
        }

        if !is_dict_data_file(&relative) {
            continue;
        }

        let destination = dicts_dir.join(&relative);
        copy_file(&path, &destination, force, report)?;
        report.dicts += 1;
    }

    Ok(())
}

fn copy_opencc_tree(
    source: &Path,
    opencc_dir: &Path,
    force: bool,
    report: &mut ImportReport,
) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file() {
            let name = path.file_name().context("opencc file name")?;
            copy_file(&path, &opencc_dir.join(name), force, report)?;
            report.opencc += 1;
        }
    }
    Ok(())
}

fn copy_file(source: &Path, destination: &Path, force: bool, report: &mut ImportReport) -> Result<()> {
    if destination.exists() && !force {
        report.skipped += 1;
        return Ok(());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::copy(source, destination).with_context(|| {
        format!(
            "copying {} to {}",
            source.display(),
            destination.display()
        )
    })?;
    Ok(())
}

/// Data the engine reads from the root of the data directory: rime's
/// punctuation/symbol tables and the word-frequency list the grammar builder
/// trains on.
fn is_punct_data_file(relative: &Path) -> bool {
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name == "essay.txt"
        || (name.ends_with(".yaml")
            && (name.starts_with("symbols") || name.starts_with("punctuation")))
}

fn is_dict_data_file(relative: &Path) -> bool {
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.ends_with(".dict.yaml")
        || (name.starts_with("custom_phrase") && name.ends_with(".txt"))
}

/// Default dictionary to deploy: the aggregator when present.
pub fn preferred_dict(dicts_dir: &Path) -> Result<Option<PathBuf>> {
    for name in ["rime_ice.dict.yaml", "pinyin.dict.yaml"] {
        let path = dicts_dir.join(name);
        if path.exists() {
            return Ok(Some(path));
        }
    }

    let Ok(entries) = fs::read_dir(dicts_dir) else {
        return Ok(None);
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_dict_data_file(path))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.ends_with(".dict.yaml"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    Ok(paths.into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "yunshu-import-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
    }

    #[test]
    fn imports_only_data_files() {
        let root = temp_root("only-data");
        let source = root.join("rime");
        let dest = root.join("data");

        write(&source.join("rime_ice.dict.yaml"), "---\nname: rime_ice\n...\n");
        write(&source.join("cn_dicts/8105.dict.yaml"), "---\nname: 8105\n...\n");
        write(&source.join("custom_phrase.txt"), "云书\tyunshu\t1\n");
        write(&source.join("opencc/emoji.json"), "{}");
        write(&source.join("opencc/emoji.txt"), "😀\t笑\n");
        write(&source.join("default.yaml"), "menu: {}\n");
        write(&source.join("rime_ice.schema.yaml"), "schema: {}\n");
        write(&source.join("rime_ice.custom.yaml"), "patch: {}\n");
        write(&source.join("lua/filter.lua"), "return {}\n");
        write(&source.join("build/old.table.bin"), "x");
        write(&source.join("symbols_v.yaml"), "symbols: {}\n");
        write(&source.join("punctuation.yaml"), "half_shape: {}\n");
        write(&source.join("essay.txt"), "你好\t981\n");

        let report = import_data(&source, &dest, false).unwrap();
        assert_eq!(report.dicts, 3);
        assert_eq!(report.opencc, 2);

        assert!(dest.join("dicts/rime_ice.dict.yaml").exists());
        assert!(dest.join("dicts/cn_dicts/8105.dict.yaml").exists());
        assert!(dest.join("dicts/custom_phrase.txt").exists());
        assert!(dest.join("opencc/emoji.json").exists());
        // Punctuation data lives at the top of the data directory, where the
        // punctuator loads it from.
        assert!(dest.join("symbols_v.yaml").exists());
        assert!(dest.join("punctuation.yaml").exists());
        assert!(dest.join("essay.txt").exists());
        assert!(!dest.join("dicts/default.yaml").exists());
        assert!(!dest.join("dicts/rime_ice.schema.yaml").exists());
        assert!(!dest.join("dicts/rime_ice.custom.yaml").exists());
        assert!(!dest.join("dicts/lua").exists());
        assert!(!dest.join("dicts/build").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_files_are_kept_without_force() {
        let root = temp_root("force");
        let source = root.join("rime");
        let dest = root.join("data");
        write(&source.join("cn_dicts/8105.dict.yaml"), "new\n");
        write(&dest.join("dicts/cn_dicts/8105.dict.yaml"), "old\n");

        let report = import_data(&source, &dest, false).unwrap();
        assert_eq!(report.skipped, 1);
        assert_eq!(
            fs::read_to_string(dest.join("dicts/cn_dicts/8105.dict.yaml")).unwrap(),
            "old\n"
        );

        import_data(&source, &dest, true).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("dicts/cn_dicts/8105.dict.yaml")).unwrap(),
            "new\n"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn preferred_dict_prefers_aggregator() {
        let root = temp_root("preferred");
        write(&root.join("8105.dict.yaml"), "x");
        write(&root.join("base.dict.yaml"), "x");
        write(&root.join("rime_ice.dict.yaml"), "x");
        let preferred = preferred_dict(&root).unwrap().unwrap();
        assert_eq!(preferred.file_name().unwrap(), "rime_ice.dict.yaml");
        let _ = fs::remove_dir_all(&root);
    }
}
