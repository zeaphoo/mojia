//! yunshu-cli: offline maintenance commands.
//!
//! Dictionary compilation deliberately lives here, not in the engine: the
//! engine must be able to serve the first key press immediately.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use yunshu_core::{compile_dict, save_compiled_dict};
use yunshu_core::Dictionary;

mod data;
mod selftest;
use yunshu_engine::dict::{data_dir, prism_path, table_path};

/// Minimal dictionary shipped for smoke tests / first run.
const MINI_DICT: &str = include_str!("../../../data/mini.dict.yaml");

#[derive(Parser, Debug)]
#[command(name = "yunshu-cli", about = "Yunshu maintenance CLI", version = yunshu_engine::VERSION)]
struct Args {
    /// Override the data directory.
    #[arg(long, global = true, env = "YUNSHU_DATA_DIR")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Compile a .dict.yaml into the binary dictionary used by the engine.
    Deploy {
        /// Source .dict.yaml. Defaults to the first file in <data>/dicts/,
        /// creating the bundled mini dictionary when none exists.
        #[arg(long)]
        dict: Option<PathBuf>,

        /// Use the bundled mini dictionary even if other dicts exist.
        #[arg(long)]
        mini: bool,
    },
    /// Show where data lives and whether a dictionary has been deployed.
    Info,
    /// Print the data directory.
    Path,
    /// Manage imported dictionary data.
    Data {
        #[command(subcommand)]
        command: DataCommand,
    },
    /// Talk to ibus-daemon like an application and verify end-to-end input.
    Selftest,
}

#[derive(Subcommand, Debug)]
enum DataCommand {
    /// Copy rime-ice data files (not its configuration) into the data directory.
    Import {
        /// Directory that contains `cn_dicts/`, `opencc/`, `custom_phrase.txt`, ...
        #[arg(long, value_name = "DIR")]
        from: PathBuf,

        /// Overwrite files that already exist.
        #[arg(long)]
        force: bool,
    },
}

fn main() -> Result<()> {
    let args = Args::parse();
    let dir = args.data_dir.unwrap_or_else(data_dir);

    match args.command {
        Command::Deploy { dict, mini } => deploy(&dir, dict, mini),
        Command::Info => info(&dir),
        Command::Path => {
            println!("{}", dir.display());
            Ok(())
        }
        Command::Data { command } => match command {
            DataCommand::Import { from, force } => import_data(&dir, &from, force),
        },
        Command::Selftest => selftest::run(),
    }
}

fn deploy(dir: &Path, dict: Option<PathBuf>, force_mini: bool) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;

    let source = match dict {
        Some(path) => path,
        None if force_mini => write_mini_dict(dir)?,
        None => match first_dict(dir)? {
            Some(path) => path,
            None => write_mini_dict(dir)?,
        },
    };

    if !source.exists() {
        bail!("dictionary source not found: {}", source.display());
    }

    let root = source.parent().unwrap_or_else(|| Path::new("."));
    println!("compiling {} ...", source.display());
    let started = std::time::Instant::now();
    let compiled = compile_dict(&source, root)
        .with_context(|| format!("compiling {}", source.display()))?;

    let (prism, table) = (prism_path(dir), table_path(dir));
    save_compiled_dict(&compiled, &prism, &table).context("writing compiled dictionary")?;

    println!(
        "compiled {} entries ({} skipped) from {} syllables in {:.2}s",
        compiled.num_entries,
        compiled.skipped,
        compiled.syllabary.len(),
        started.elapsed().as_secs_f32(),
    );
    println!("  prism: {}", prism.display());
    println!("  table: {}", table.display());

    // Verify the artifact the engine will actually load.
    let dict = Dictionary::load(&prism, &table).context("reloading compiled dictionary")?;
    debug_assert_eq!(dict.num_tables(), 1);
    println!("verified: {} syllables in prism", dict.prism().num_syllables());
    Ok(())
}

fn info(dir: &Path) -> Result<()> {
    println!("data dir: {}", dir.display());
    for (label, path) in [("prism", prism_path(dir)), ("table", table_path(dir))] {
        match std::fs::metadata(&path) {
            Ok(meta) => println!("  {label}: {} ({} bytes)", path.display(), meta.len()),
            Err(_) => println!("  {label}: missing ({})", path.display()),
        }
    }
    match first_dict(dir)? {
        Some(path) => println!("  source dict: {}", path.display()),
        None => println!("  source dict: none (run `yunshu-cli deploy --mini`)"),
    }
    Ok(())
}

/// Preferred source dictionary in `<data>/dicts`: aggregator first, then
/// `pinyin.dict.yaml`, then the first `*.dict.yaml` in sorted order.
fn first_dict(dir: &Path) -> Result<Option<PathBuf>> {
    data::preferred_dict(&dir.join("dicts"))
}

fn import_data(dir: &Path, from: &Path, force: bool) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let report = data::import_data(from, dir, force)?;
    println!(
        "imported {} dictionaries and {} OpenCC files from {} ({} skipped)",
        report.dicts,
        report.opencc,
        from.display(),
        report.skipped,
    );
    println!("  data: {}", dir.display());
    println!("  next: yunshu-cli deploy");
    Ok(())
}

fn write_mini_dict(dir: &Path) -> Result<PathBuf> {
    let dicts = dir.join("dicts");
    std::fs::create_dir_all(&dicts)
        .with_context(|| format!("creating {}", dicts.display()))?;
    let path = dicts.join("mini.dict.yaml");
    std::fs::write(&path, MINI_DICT).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote bundled mini dictionary to {}", path.display());
    Ok(path)
}
